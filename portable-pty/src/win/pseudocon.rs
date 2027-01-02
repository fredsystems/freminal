use super::WinChild;
use crate::cmdbuilder::{CommandBuilder, spawn_failure_message};
use crate::win::procthreadattr::ProcThreadAttributeList;
use anyhow::{Error, bail, ensure};
use conv2::ValueFrom;
use filedescriptor::{FileDescriptor, OwnedHandle};
use shared_library::shared_library;
use std::ffi::OsString;
use std::io::Error as IoError;
use std::os::windows::ffi::OsStringExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex};
use std::{mem, ptr};
use windows_sys::Win32::Foundation::{HANDLE, INVALID_HANDLE_VALUE, S_OK};
use windows_sys::Win32::System::Console::{COORD, HPCON};
use windows_sys::Win32::System::Threading::{
    CREATE_UNICODE_ENVIRONMENT, CreateProcessW, EXTENDED_STARTUPINFO_PRESENT, PROCESS_INFORMATION,
    STARTF_USESTDHANDLES, STARTUPINFOEXW,
};
use windows_sys::core::HRESULT;

/// Flag to inherit the cursor position from the parent console.
pub const PSEUDOCONSOLE_INHERIT_CURSOR: u32 = 0x1;

pub const PSEUDOCONSOLE_RESIZE_QUIRK: u32 = 0x2;
pub const PSEUDOCONSOLE_WIN32_INPUT_MODE: u32 = 0x4;

shared_library!(ConPtyFuncs,
    pub fn CreatePseudoConsole(
        size: COORD,
        hInput: HANDLE,
        hOutput: HANDLE,
        flags: u32,
        hpc: *mut HPCON
    ) -> HRESULT,
    pub fn ResizePseudoConsole(hpc: HPCON, size: COORD) -> HRESULT,
    pub fn ClosePseudoConsole(hpc: HPCON),
);

fn load_conpty() -> anyhow::Result<ConPtyFuncs> {
    // If the kernel doesn't export these functions then their system is
    // too old and we cannot run.
    let kernel = ConPtyFuncs::open(Path::new("kernel32.dll")).map_err(|_| {
        anyhow::anyhow!(
            "this system does not support conpty.  Windows 10 October 2018 or newer is required"
        )
    })?;

    // We prefer to use a sideloaded conpty.dll and openconsole.exe host deployed
    // alongside the application.  We check for this after checking for kernel
    // support so that we don't try to proceed and do something crazy.
    Ok(ConPtyFuncs::open(Path::new("conpty.dll")).unwrap_or(kernel))
}

static CONPTY: LazyLock<anyhow::Result<ConPtyFuncs>> = LazyLock::new(load_conpty);

/// Returns a reference to the loaded `ConPty` functions, or an error if conpty is unavailable.
fn conpty() -> anyhow::Result<&'static ConPtyFuncs> {
    CONPTY
        .as_ref()
        .map_err(|e| anyhow::anyhow!("conpty unavailable: {e}"))
}

pub struct PseudoCon {
    con: HPCON,
}

// SAFETY: `PseudoCon` wraps a pseudo-console handle, an opaque kernel object
// identifier that carries no thread affinity: `ResizePseudoConsole` and
// `ClosePseudoConsole` may be called from any thread, and the console host
// serialises concurrent calls. `PseudoCon` is the sole owner and closes the
// handle once, in `Drop`, so moving it to another thread cannot double-close.
unsafe impl Send for PseudoCon {}
// SAFETY: the only operations reachable through `&PseudoCon` are
// `ResizePseudoConsole` and spawning with the handle as an attribute value;
// both are thread-safe for the reasons given on the `Send` impl above, and
// `PseudoCon` has no interior mutability.
unsafe impl Sync for PseudoCon {}

impl Drop for PseudoCon {
    fn drop(&mut self) {
        if let Ok(funcs) = conpty() {
            // SAFETY: `self.con` is the owned handle, closed exactly once here.
            unsafe { (funcs.ClosePseudoConsole)(self.con) };
        }
    }
}

impl PseudoCon {
    pub fn new(size: COORD, input: FileDescriptor, output: FileDescriptor) -> Result<Self, Error> {
        let funcs = conpty()?;
        // An invalid pseudo-console handle (-1) until `CreatePseudoConsole` fills it in.
        let mut con: HPCON = -1;
        // SAFETY: `input` and `output` are open pipe ends owned here, and `con`
        // is a valid out-pointer for the call's duration.
        let result = unsafe {
            (funcs.CreatePseudoConsole)(
                size,
                input.as_raw_handle(),
                output.as_raw_handle(),
                PSEUDOCONSOLE_INHERIT_CURSOR
                    | PSEUDOCONSOLE_RESIZE_QUIRK
                    | PSEUDOCONSOLE_WIN32_INPUT_MODE,
                &raw mut con,
            )
        };
        // The pseudo console holds its own duplicates of these pipe ends; close
        // ours now so the child sees EOF once the master side goes away.
        drop(input);
        drop(output);
        ensure!(
            result == S_OK,
            "failed to create pseudo console: HRESULT {result}"
        );
        Ok(Self { con })
    }

    pub fn resize(&self, size: COORD) -> Result<(), Error> {
        let funcs = conpty()?;
        // SAFETY: `self.con` is the live pseudo-console handle this value owns.
        let result = unsafe { (funcs.ResizePseudoConsole)(self.con, size) };
        ensure!(
            result == S_OK,
            "failed to resize console to {}x{}: HRESULT: {}",
            size.X,
            size.Y,
            result
        );
        Ok(())
    }

    pub fn spawn_command(&self, cmd: &CommandBuilder) -> anyhow::Result<WinChild> {
        // SAFETY: `STARTUPINFOEXW` is plain data for which all-zero is valid.
        let mut si: STARTUPINFOEXW = unsafe { mem::zeroed() };
        si.StartupInfo.cb = u32::value_from(mem::size_of::<STARTUPINFOEXW>())
            .map_err(|e| anyhow::anyhow!("STARTUPINFOEXW size does not fit a u32: {e}"))?;
        // Explicitly set the stdio handles as invalid handles otherwise
        // we can end up with a weird state where the spawned process can
        // inherit the explicitly redirected output handles from its parent.
        // For example, when daemonizing wezterm-mux-server, the stdio handles
        // are redirected to a log file and the spawned process would end up
        // writing its output there instead of to the pty we just created.
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdInput = INVALID_HANDLE_VALUE;
        si.StartupInfo.hStdOutput = INVALID_HANDLE_VALUE;
        si.StartupInfo.hStdError = INVALID_HANDLE_VALUE;

        let mut attrs = ProcThreadAttributeList::with_capacity(1)?;
        attrs.set_pty(self.con)?;
        si.lpAttributeList = attrs.as_mut_ptr();

        // SAFETY: `PROCESS_INFORMATION` is plain data for which all-zero is valid.
        let mut pi: PROCESS_INFORMATION = unsafe { mem::zeroed() };

        let (mut exe, mut cmdline) = cmd.cmdline()?;
        let cwd = cmd.current_directory();
        // Bound here rather than built in the call, so that it is not freed
        // between the call and reading its error.
        let mut environment = cmd.environment_block();

        // SAFETY: the command line and environment block are NUL-terminated
        // UTF-16 buffers that outlive the call; `si` carries the attribute
        // list kept alive by `attrs`; `pi` is a valid out-pointer.
        let res = unsafe {
            CreateProcessW(
                exe.as_mut_slice().as_mut_ptr(),
                cmdline.as_mut_slice().as_mut_ptr(),
                ptr::null_mut(),
                ptr::null_mut(),
                0,
                EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT,
                environment.as_mut_slice().as_mut_ptr().cast(),
                cwd.as_ref().map_or(ptr::null(), |c| c.as_slice().as_ptr()),
                &raw mut si.StartupInfo,
                &raw mut pi,
            )
        };
        if res == 0 {
            // Read first, before any other call can overwrite it.
            let err = IoError::last_os_error();
            // `CreateProcessW` may modify the command line buffer, but not the
            // application name, so `exe` still names the program.
            let without_nul =
                |units: &[u16]| OsString::from_wide(units.strip_suffix(&[0]).unwrap_or(units));
            let program = without_nul(&exe);
            let cwd = cwd.as_deref().map(without_nul);
            let msg = spawn_failure_message(&program, cwd.as_deref(), &err);
            log::error!("{msg}");
            bail!("{msg}");
        }

        // Make sure we close out the thread handle so we don't leak it;
        // we do this simply by making it owned
        // SAFETY: `CreateProcessW` succeeded, so both handles are valid and
        // owned by us; each is wrapped exactly once.
        let _main_thread = unsafe { OwnedHandle::from_raw_handle(pi.hThread) };
        // SAFETY: as above.
        let proc = unsafe { OwnedHandle::from_raw_handle(pi.hProcess) };

        Ok(WinChild {
            proc: Mutex::new(proc),
            waiter: Arc::default(),
        })
    }
}
