//! Working with pseudo-terminals

use crate::{
    Child, CommandBuilder, ControllingTty, MasterPty, PtyPair, PtySize, PtySystem, SlavePty,
};
use anyhow::{Error, bail};
use conv2::ValueInto;
use filedescriptor::FileDescriptor;
use libc::{self, winsize};
use std::cell::RefCell;
use std::ffi::OsStr;
use std::io::{Read, Write};
use std::os::fd::AsFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::io::{AsRawFd, FromRawFd};
use std::os::unix::process::CommandExt;
use std::path::PathBuf;
use std::{io, mem, ptr};

pub use std::os::unix::io::RawFd;

#[derive(Default)]
pub struct UnixPtySystem {}

/// Converts an `ioctl` request constant to the request type this platform's
/// `ioctl` takes. libc types the constants and the parameter differently per
/// platform (`c_ulong`, `c_int`, `c_uint`), so the destination is inferred
/// from the call site.
fn ioctl_request<T, R>(code: T) -> io::Result<R>
where
    T: Copy + std::fmt::Display + ValueInto<R>,
{
    code.value_into().map_err(|_| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("ioctl request {code} does not fit this platform's ioctl request type"),
        )
    })
}

fn openpty(size: PtySize) -> anyhow::Result<(UnixMasterPty, UnixSlavePty)> {
    let mut master: RawFd = -1;
    let mut slave: RawFd = -1;

    let mut size = winsize {
        ws_row: size.rows,
        ws_col: size.cols,
        ws_xpixel: size.pixel_width,
        ws_ypixel: size.pixel_height,
    };

    // BSD-derived libcs declare `openpty`'s window-size parameter as `*mut`
    // while glibc and musl declare `*const`. A mutable raw pointer coerces to
    // both, so binding it once serves every platform.
    let size_ptr = &raw mut size;

    // SAFETY: `openpty` requires `master` and `slave` to be writable `c_int`s
    // and the window size to be readable; the name and termios arguments are
    // optional and passed null. All three locals outlive the call.
    let result = unsafe {
        libc::openpty(
            &raw mut master,
            &raw mut slave,
            ptr::null_mut(),
            ptr::null_mut(),
            size_ptr,
        )
    };

    if result != 0 {
        bail!("failed to openpty: {:?}", io::Error::last_os_error());
    }

    let tty_name = tty_name(slave);

    let master = UnixMasterPty {
        // SAFETY: `openpty` succeeded, so `master` is a freshly opened
        // descriptor that nothing else owns; this is the only wrapper for it.
        fd: PtyFd(unsafe { FileDescriptor::from_raw_fd(master) }),
        took_writer: RefCell::new(false),
        tty_name,
    };
    let slave = UnixSlavePty {
        // SAFETY: as for `master`: `slave` is a freshly opened descriptor
        // that only this wrapper owns.
        fd: PtyFd(unsafe { FileDescriptor::from_raw_fd(slave) }),
    };

    // Ensure that these descriptors will get closed when we execute
    // the child process.  This is done after constructing the Pty
    // instances so that we ensure that the Ptys get drop()'d if
    // the cloexec() functions fail (unlikely!).
    cloexec(master.fd.as_raw_fd())?;
    cloexec(slave.fd.as_raw_fd())?;

    Ok((master, slave))
}

impl PtySystem for UnixPtySystem {
    fn openpty(&self, size: PtySize) -> anyhow::Result<PtyPair> {
        let (master, slave) = openpty(size)?;
        Ok(PtyPair {
            master: Box::new(master),
            slave: Box::new(slave),
        })
    }
}

struct PtyFd(pub FileDescriptor);
impl std::ops::Deref for PtyFd {
    type Target = FileDescriptor;
    fn deref(&self) -> &FileDescriptor {
        &self.0
    }
}
impl std::ops::DerefMut for PtyFd {
    fn deref_mut(&mut self) -> &mut FileDescriptor {
        &mut self.0
    }
}

impl Read for PtyFd {
    fn read(&mut self, buf: &mut [u8]) -> Result<usize, io::Error> {
        match self.0.read(buf) {
            Err(ref e) if e.raw_os_error() == Some(libc::EIO) => {
                // EIO indicates that the slave pty has been closed.
                // Treat this as EOF so that std::io::Read::read_to_string
                // and similar functions gracefully terminate when they
                // encounter this condition
                Ok(0)
            }
            x => x,
        }
    }
}

impl crate::PtyReader for PtyFd {
    fn as_fd(&self) -> Option<std::os::fd::BorrowedFd<'_>> {
        Some(AsFd::as_fd(&self.0))
    }

    fn get_termios(&self) -> Option<nix::sys::termios::Termios> {
        // The reader fd is a clone of the master fd (see
        // `try_clone_reader`/`try_clone_reader_termios`), so it refers to the
        // same pty and reports the same termios as the master would.
        nix::sys::termios::tcgetattr(self.0.as_fd()).ok()
    }
}

fn tty_name(fd: RawFd) -> Option<PathBuf> {
    let mut buf: Vec<std::ffi::c_char> = vec![0; 128];

    loop {
        // SAFETY: `ttyname_r` writes at most `buf.len()` bytes into `buf`,
        // which is a live, writable buffer of exactly that length; `fd` is a
        // plain number the call validates itself.
        let res = unsafe { libc::ttyname_r(fd, buf.as_mut_ptr(), buf.len()) };

        if res == libc::ERANGE {
            if buf.len() > 64 * 1024 {
                // on macOS, if the buf is "too big", ttyname_r can
                // return ERANGE, even though that is supposed to
                // indicate buf is "too small".
                return None;
            }
            buf.resize(buf.len() * 2, 0);
            continue;
        }

        return if res == 0 {
            // SAFETY: `ttyname_r` returned 0, so it wrote a NUL-terminated
            // name inside `buf`, which stays borrowed while `cstr` is used.
            let cstr = unsafe { std::ffi::CStr::from_ptr(buf.as_ptr()) };
            let osstr = OsStr::from_bytes(cstr.to_bytes());
            Some(PathBuf::from(osstr))
        } else {
            None
        };
    }
}

/// On Big Sur, Cocoa leaks various file descriptors to child processes,
/// so we need to make a pass through the open descriptors beyond just the
/// stdio descriptors and close them all out.
///
/// This is approximately equivalent to the darwin `posix_spawnattr_setflags`
/// option `POSIX_SPAWN_CLOEXEC_DEFAULT` which is used as a bit of a cheat
/// on macOS.
/// On Linux, gnome/mutter leak shell extension fds to wezterm too, so we
/// also need to make an effort to clean up the mess.
///
/// This function enumerates the open filedescriptors in the current process
/// and marks each one numbered 3 or higher close-on-exec, so that every
/// descriptor except the stdio streams is closed when the program is
/// executed.
///
/// The descriptors are marked rather than closed immediately because the
/// standard library reports an exec failure to the parent through a
/// close-on-exec pipe.  Closing that pipe here would make the parent see
/// end-of-file, as if exec had succeeded, and the error (for example a script
/// whose interpreter does not exist) would be lost.  A descriptor that is
/// already close-on-exec stays open until exec, so the pipe survives a
/// failed exec and the parent receives the error.
///
/// The implementation of this function relies on `/dev/fd` being available
/// to provide the list of open fds.  Any errors in enumerating or marking
/// the fds are silently ignored.
pub fn close_random_fds() {
    // FreeBSD, macOS and presumably other BSDish systems have /dev/fd as
    // a directory listing the current fd numbers for the process.
    //
    // On Linux, /dev/fd is a symlink to /proc/self/fd
    if let Ok(dir) = std::fs::read_dir("/dev/fd") {
        let mut fds = vec![];
        for entry in dir {
            if let Some(num) = entry
                .ok()
                .map(|e| e.file_name())
                .and_then(|s| s.into_string().ok())
                .and_then(|n| n.parse::<libc::c_int>().ok())
                && num > 2
            {
                fds.push(num);
            }
        }
        for fd in fds {
            // SAFETY: `fcntl` with `F_GETFD`/`F_SETFD` only reads or changes the
            // descriptor flags of the fd number it is given; it touches no memory
            // and does not close or reuse the descriptor. A number that went stale
            // (such as the directory handle used for enumeration) makes `fcntl`
            // fail with `EBADF`, which is ignored.
            unsafe {
                let flags = libc::fcntl(fd, libc::F_GETFD);
                if flags >= 0 {
                    libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
                }
            }
        }
    }
}

impl PtyFd {
    fn resize(&self, size: PtySize) -> Result<(), Error> {
        let ws_size = winsize {
            ws_row: size.rows,
            ws_col: size.cols,
            ws_xpixel: size.pixel_width,
            ws_ypixel: size.pixel_height,
        };

        let request = ioctl_request(libc::TIOCSWINSZ)?;
        // SAFETY: `TIOCSWINSZ` reads one `winsize` through the pointer, and
        // `ws_size` is a live local; the fd is open because `self` owns it.
        if unsafe { libc::ioctl(self.0.as_raw_fd(), request, &raw const ws_size) } != 0 {
            bail!(
                "failed to ioctl(TIOCSWINSZ): {:?}",
                io::Error::last_os_error()
            );
        }

        Ok(())
    }

    fn get_size(&self) -> Result<PtySize, Error> {
        // SAFETY: `winsize` is plain integers, for which all-zero is valid.
        let mut size: winsize = unsafe { mem::zeroed() };
        let request = ioctl_request(libc::TIOCGWINSZ)?;
        // SAFETY: `TIOCGWINSZ` writes one `winsize` through the pointer, and
        // `size` is a live, writable local; the fd is open because `self` owns it.
        if unsafe { libc::ioctl(self.0.as_raw_fd(), request, &raw mut size) } != 0 {
            bail!(
                "failed to ioctl(TIOCGWINSZ): {:?}",
                io::Error::last_os_error()
            );
        }
        Ok(PtySize {
            rows: size.ws_row,
            cols: size.ws_col,
            pixel_width: size.ws_xpixel,
            pixel_height: size.ws_ypixel,
        })
    }

    fn spawn_command(&self, builder: &CommandBuilder) -> anyhow::Result<std::process::Child> {
        let configured_umask = builder.umask;

        let mut cmd = builder.as_command()?;
        let controlling_tty = builder.get_controlling_tty();
        // Converted before the fork: the closure below runs between `fork` and
        // `exec`, where it must not do anything that can fail to convert.
        let tiocsctty = ioctl_request(libc::TIOCSCTTY)?;

        // SAFETY: `pre_exec` closures run in the forked child before `exec`,
        // where POSIX allows only async-signal-safe calls once the parent is
        // multithreaded. The closure calls `signal`, `sigprocmask`, `setsid`,
        // `ioctl`, `fcntl` and `umask`, all of which are. It also calls
        // `close_random_fds`, which is not: it collects the `/dev/fd` entries
        // into a `Vec`, so it allocates between fork and exec. That is sound
        // in practice only because glibc, musl and macOS libSystem keep malloc
        // usable in the child after fork (their fork handlers reset the
        // allocator locks); it is not guaranteed by POSIX. The closure
        // captures plain `Copy` values, so nothing it touches is shared with
        // another thread of the parent.
        unsafe {
            cmd.stdin(self.as_stdio()?)
                .stdout(self.as_stdio()?)
                .stderr(self.as_stdio()?)
                .pre_exec(move || {
                    // Clean up a few things before we exec the program
                    // Clear out any potentially problematic signal
                    // dispositions that we might have inherited
                    for signo in &[
                        libc::SIGCHLD,
                        libc::SIGHUP,
                        libc::SIGINT,
                        libc::SIGQUIT,
                        libc::SIGTERM,
                        libc::SIGALRM,
                    ] {
                        libc::signal(*signo, libc::SIG_DFL);
                    }

                    // `sigset_t` is plain integers, so all-zero is the empty set.
                    let empty_set: libc::sigset_t = std::mem::zeroed();
                    libc::sigprocmask(
                        libc::SIG_SETMASK,
                        &raw const empty_set,
                        std::ptr::null_mut(),
                    );

                    // Establish ourselves as a session leader.
                    if libc::setsid() == -1 {
                        return Err(io::Error::last_os_error());
                    }

                    if controlling_tty == ControllingTty::Acquire {
                        // Set the pty as the controlling terminal.
                        // Failure to do this means that delivery of
                        // SIGWINCH won't happen when we resize the
                        // terminal, among other undesirable effects.
                        if libc::ioctl(0, tiocsctty, 0) == -1 {
                            return Err(io::Error::last_os_error());
                        }
                    }

                    close_random_fds();

                    if let Some(mask) = configured_umask {
                        libc::umask(mask);
                    }

                    Ok(())
                })
        };

        let mut child = cmd.spawn()?;

        // Ensure that we close out the slave fds that Child retains;
        // they are not what we need (we need the master side to reference
        // them) and won't work in the usual way anyway.
        // In practice these are None, but it seems best to be move them
        // out in case the behavior of Command changes in the future.
        child.stdin.take();
        child.stdout.take();
        child.stderr.take();

        Ok(child)
    }
}

/// Represents the master end of a pty.
/// The file descriptor will be closed when the Pty is dropped.
struct UnixMasterPty {
    fd: PtyFd,
    took_writer: RefCell<bool>,
    tty_name: Option<PathBuf>,
}

/// Represents the slave end of a pty.
/// The file descriptor will be closed when the Pty is dropped.
struct UnixSlavePty {
    fd: PtyFd,
}

/// Helper function to set the close-on-exec flag for a raw descriptor
fn cloexec(fd: RawFd) -> Result<(), Error> {
    // SAFETY: `F_GETFD` only reads the descriptor flags of the number it is
    // given; it touches no memory, and a bad number fails with `EBADF`.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFD) };
    if flags == -1 {
        bail!(
            "fcntl to read flags failed: {:?}",
            io::Error::last_os_error()
        );
    }
    // SAFETY: `F_SETFD` only changes the descriptor flags of the number it is
    // given; it touches no memory, and a bad number fails with `EBADF`.
    let result = unsafe { libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC) };
    if result == -1 {
        bail!(
            "fcntl to set CLOEXEC failed: {:?}",
            io::Error::last_os_error()
        );
    }
    Ok(())
}

impl SlavePty for UnixSlavePty {
    fn spawn_command(
        &self,
        builder: CommandBuilder,
    ) -> Result<Box<dyn Child + Send + Sync>, Error> {
        Ok(Box::new(self.fd.spawn_command(&builder)?))
    }
}

impl MasterPty for UnixMasterPty {
    fn resize(&self, size: PtySize) -> Result<(), Error> {
        self.fd.resize(size)
    }

    fn get_size(&self) -> Result<PtySize, Error> {
        self.fd.get_size()
    }

    fn try_clone_reader(&self) -> Result<Box<dyn Read + Send>, Error> {
        let fd = PtyFd(self.fd.try_clone()?);
        Ok(Box::new(fd))
    }

    fn try_clone_reader_termios(&self) -> Result<Box<dyn crate::PtyReader>, Error> {
        let fd = PtyFd(self.fd.try_clone()?);
        Ok(Box::new(fd))
    }

    fn take_writer(&self) -> Result<Box<dyn Write + Send>, Error> {
        if *self.took_writer.borrow() {
            anyhow::bail!("cannot take writer more than once");
        }
        *self.took_writer.borrow_mut() = true;
        let fd = PtyFd(self.fd.try_clone()?);
        Ok(Box::new(UnixMasterWriter { fd }))
    }

    fn as_raw_fd(&self) -> Option<RawFd> {
        Some(self.fd.0.as_raw_fd())
    }

    fn tty_name(&self) -> Option<PathBuf> {
        self.tty_name.clone()
    }

    fn process_group_leader(&self) -> Option<libc::pid_t> {
        // SAFETY: `tcgetpgrp` only reads the foreground process group of the
        // terminal behind the fd, which `self` keeps open; it touches no memory.
        match unsafe { libc::tcgetpgrp(self.fd.0.as_raw_fd()) } {
            pid if pid > 0 => Some(pid),
            _ => None,
        }
    }

    fn get_termios(&self) -> Option<nix::sys::termios::Termios> {
        nix::sys::termios::tcgetattr(self.fd.0.as_fd()).ok()
    }
}

/// The writable end of the master side of a pty.
///
/// Dropping it closes its copy of the file descriptor and writes nothing:
/// a newline written then would complete whatever line the program on the
/// slave side was still reading, as if Enter had been pressed. A program
/// that reads until end of file must be sent the EOF character on an empty
/// line before the writer is dropped.
struct UnixMasterWriter {
    fd: PtyFd,
}

impl Write for UnixMasterWriter {
    fn write(&mut self, buf: &[u8]) -> Result<usize, io::Error> {
        self.fd.write(buf)
    }
    fn flush(&mut self) -> Result<(), io::Error> {
        self.fd.flush()
    }
}

#[cfg(test)]
mod termios_reader_tests {
    use crate::{PtySize, PtySystem};
    use nix::sys::termios::{LocalFlags, SetArg, tcgetattr, tcsetattr};
    use std::os::fd::AsFd;

    fn open_pair() -> crate::PtyPair {
        super::UnixPtySystem::default()
            .openpty(PtySize {
                rows: 24,
                cols: 80,
                pixel_width: 0,
                pixel_height: 0,
            })
            .expect("openpty")
    }

    // The termios-capable reader clone must observe the SAME termios flags as
    // the underlying pty: its fd is a clone of the master fd, referring to the
    // same terminal. This is the invariant the event-driven echo-off detection
    // relies on (the reader thread reads termios off its reader clone, not the
    // master).
    #[test]
    fn reader_termios_reflects_slave_echo_canonical_state() {
        let pair = open_pair();
        let reader = pair
            .master
            .try_clone_reader_termios()
            .expect("try_clone_reader_termios");

        // Baseline: a freshly opened pty has ECHO and ICANON set (cooked mode).
        let base = reader.get_termios().expect("get_termios baseline");
        assert!(
            base.local_flags.contains(LocalFlags::ECHO),
            "fresh pty should have ECHO set"
        );
        assert!(
            base.local_flags.contains(LocalFlags::ICANON),
            "fresh pty should have ICANON set"
        );

        // Simulate a password prompt: disable ECHO, keep ICANON, applied via
        // the master fd (a stand-in for what `sudo`/`getpass` does on the slave
        // side — both ends share one termios).
        let raw_fd = pair.master.as_raw_fd().expect("as_raw_fd");
        // SAFETY: raw_fd is a valid, open master fd owned by `pair` for the
        // duration of this test.
        let borrowed = unsafe { std::os::fd::BorrowedFd::borrow_raw(raw_fd) };
        let mut t = tcgetattr(borrowed.as_fd()).expect("tcgetattr");
        t.local_flags.remove(LocalFlags::ECHO);
        t.local_flags.insert(LocalFlags::ICANON);
        tcsetattr(borrowed.as_fd(), SetArg::TCSANOW, &t).expect("tcsetattr");

        // The reader clone must now report the password-prompt state.
        let updated = reader.get_termios().expect("get_termios updated");
        assert!(
            !updated.local_flags.contains(LocalFlags::ECHO),
            "reader clone should observe ECHO cleared"
        );
        assert!(
            updated.local_flags.contains(LocalFlags::ICANON),
            "reader clone should observe ICANON still set"
        );
    }

    // The reader exposes the descriptor it reads, a dup of the master's, so a
    // reader thread can poll it together with a wake descriptor.
    #[test]
    fn the_reader_descriptor_polls_readable_when_the_slave_writes() {
        use filedescriptor::{POLLIN, pollfd};
        use std::io::Write;
        use std::os::fd::AsRawFd;
        use std::sync::mpsc;
        use std::time::Duration;

        let pair = open_pair();
        let reader = pair
            .master
            .try_clone_reader_termios()
            .expect("try_clone_reader_termios");
        let raw = reader
            .as_fd()
            .expect("a pty reader has a descriptor")
            .as_raw_fd();
        assert_ne!(
            Some(raw),
            pair.master.as_raw_fd(),
            "the reader descriptor is a dup, not the master's own"
        );

        let mut idle = [pollfd {
            fd: raw,
            events: POLLIN,
            revents: 0,
        }];
        assert_eq!(
            filedescriptor::poll(&mut idle, Some(Duration::ZERO)).expect("poll idle"),
            0,
            "nothing is readable before the slave writes"
        );

        let path = pair.master.tty_name().expect("tty_name");
        let mut slave = std::fs::OpenOptions::new()
            .write(true)
            .open(path)
            .expect("open slave");
        slave.write_all(b"hello\n").expect("write slave");

        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut fds = [pollfd {
                fd: raw,
                events: POLLIN,
                revents: 0,
            }];
            let result = filedescriptor::poll(&mut fds, None).map(|_| fds[0].revents);
            let _ = tx.send(result);
        });
        let revents = rx
            .recv_timeout(Duration::from_secs(10))
            .expect("poll returned in time")
            .expect("poll succeeded");
        assert_ne!(revents & POLLIN, 0, "the reader descriptor is readable");
    }
}

#[cfg(test)]
mod spawn_failure_tests {
    use crate::{CommandBuilder, PtySize, PtySystem};
    use std::io::ErrorKind;
    use std::os::unix::fs::PermissionsExt;

    // When the program cannot be executed because its `#!` interpreter does not
    // exist, the spawn must report that failure to the caller. Closing every
    // descriptor in the child before exec would also close the pipe the standard
    // library uses to return the exec error, and the spawn would wrongly succeed.
    #[test]
    fn spawn_reports_error_when_script_interpreter_is_missing() {
        let dir = freminal_common::test_temp::tempdir().expect("tempdir");
        let script = dir.path().join("broken-interpreter.sh");
        // The script is written by a separate `sh` process, never by this
        // one. A descriptor this process held open for writing could be copied
        // into a child forked by a concurrently running test and stay open
        // until that child execs, making the exec below fail with `ETXTBSY`.
        let status = std::process::Command::new("sh")
            .arg("-c")
            .arg(r#"printf '%s\n' "$1" > "$2""#)
            .arg("sh")
            .arg("#!/nonexistent/interpreter-for-freminal-test")
            .arg(&script)
            .status()
            .expect("run sh to write the script");
        assert!(status.success(), "writing the script failed: {status:?}");
        std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755))
            .expect("make the script executable");

        let pair = super::UnixPtySystem::default()
            .openpty(PtySize::default())
            .expect("openpty");
        let result = pair.slave.spawn_command(CommandBuilder::new(&script));

        let Err(err) = result else {
            panic!("spawning a script with a missing interpreter must fail");
        };
        let io_err = err
            .downcast_ref::<std::io::Error>()
            .unwrap_or_else(|| panic!("error is not an io::Error: {err:?}"));
        assert_eq!(io_err.kind(), ErrorKind::NotFound, "{io_err:?}");
    }
}

#[cfg(test)]
mod writer_drop_tests {
    use crate::{MasterPty, PtySize};
    use nix::sys::termios::{LocalFlags, SetArg, SpecialCharacterIndices, tcgetattr, tcsetattr};
    use std::io::{Read, Write};
    use std::os::fd::AsFd;

    // Dropping the writer must add nothing to the terminal's input. A
    // terminal emulator drops it when a pane closes; a newline written then
    // completes the line the user was still typing, and the shell runs it.
    //
    // The slave is put in non-canonical mode so every byte that reaches it can
    // be read at once, whether or not it ends a line. After the writer is
    // dropped a sentinel goes in through the master's own descriptor, so
    // everything read up to the sentinel is exactly what the slave received.
    #[test]
    fn dropping_the_writer_adds_nothing_to_the_slave_input() {
        let (master, slave) = super::openpty(PtySize {
            rows: 24,
            cols: 80,
            pixel_width: 0,
            pixel_height: 0,
        })
        .expect("openpty");

        let mut t = tcgetattr(slave.fd.0.as_fd()).expect("tcgetattr");
        t.local_flags.remove(LocalFlags::ICANON | LocalFlags::ECHO);
        // A read returns what is there, or nothing after one second, so a
        // missing sentinel fails the test instead of hanging it.
        t.control_chars[SpecialCharacterIndices::VMIN as usize] = 0;
        t.control_chars[SpecialCharacterIndices::VTIME as usize] = 10;
        tcsetattr(slave.fd.0.as_fd(), SetArg::TCSANOW, &t).expect("tcsetattr");

        let mut writer = master.take_writer().expect("take_writer");
        writer.write_all(b"typed").expect("write typed bytes");
        drop(writer);

        let mut sentinel = master.fd.try_clone().expect("clone master fd");
        sentinel.write_all(b"|end").expect("write sentinel");

        let mut slave_fd = slave.fd;
        let mut received = Vec::new();
        let mut buf = [0u8; 64];
        while !received.ends_with(b"|end") {
            let n = slave_fd.read(&mut buf).expect("read slave");
            assert!(n > 0, "the sentinel did not arrive; received {received:?}");
            received.extend_from_slice(&buf[..n]);
        }
        assert_eq!(
            String::from_utf8_lossy(&received),
            "typed|end",
            "the slave must receive only what was written, nothing on drop"
        );
    }
}
