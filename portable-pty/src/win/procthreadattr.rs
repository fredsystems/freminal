use anyhow::{Error, ensure};
use std::io::Error as IoError;
use std::{mem, ptr};
use windows_sys::Win32::System::Console::HPCON;
use windows_sys::Win32::System::Threading::{
    DeleteProcThreadAttributeList, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    UpdateProcThreadAttribute,
};

const PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE: usize = 0x0002_0016;

pub struct ProcThreadAttributeList {
    /// Backed by `usize` words, not bytes, so the buffer has the pointer
    /// alignment `PROC_THREAD_ATTRIBUTE_LIST` requires.
    data: Vec<usize>,
}

impl ProcThreadAttributeList {
    pub fn with_capacity(num_attributes: u32) -> Result<Self, Error> {
        let mut bytes_required: usize = 0;
        // SAFETY: a null list asks the call only to report the required size
        // through `bytes_required`, a valid `usize` for the call's duration.
        unsafe {
            InitializeProcThreadAttributeList(
                ptr::null_mut(),
                num_attributes,
                0,
                &raw mut bytes_required,
            )
        };
        // Allocate the buffer zero-initialized rather than
        // `with_capacity` + `set_len` (which would expose uninitialized
        // bytes as an initialized `&mut [u8]` — UB, flagged by
        // `clippy::uninit_vec`). The win32 APIs below populate the bytes;
        // the extra memset of this small buffer is negligible.
        let mut data = vec![0usize; bytes_required.div_ceil(mem::size_of::<usize>())];

        let attr_ptr = data.as_mut_slice().as_mut_ptr().cast();
        // SAFETY: `data` is zeroed, `usize`-aligned and at least
        // `bytes_required` bytes, as the size query above demanded.
        let res = unsafe {
            InitializeProcThreadAttributeList(attr_ptr, num_attributes, 0, &raw mut bytes_required)
        };
        ensure!(
            res != 0,
            "InitializeProcThreadAttributeList failed: {}",
            IoError::last_os_error()
        );
        Ok(Self { data })
    }

    pub const fn as_mut_ptr(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.data.as_mut_slice().as_mut_ptr().cast()
    }

    pub fn set_pty(&mut self, con: HPCON) -> Result<(), Error> {
        // SAFETY: the list was initialised in `with_capacity` and `con` is a
        // live pseudo-console handle that outlives the attribute list's use;
        // the attribute value is the handle itself, sized `size_of::<HPCON>()`.
        let res = unsafe {
            UpdateProcThreadAttribute(
                self.as_mut_ptr(),
                0,
                PROC_THREAD_ATTRIBUTE_PSEUDOCONSOLE,
                // The attribute value is the handle itself, passed as a pointer.
                ptr::with_exposed_provenance(con.cast_unsigned()),
                mem::size_of::<HPCON>(),
                ptr::null_mut(),
                ptr::null_mut(),
            )
        };
        ensure!(
            res != 0,
            "UpdateProcThreadAttribute failed: {}",
            IoError::last_os_error()
        );
        Ok(())
    }
}

impl Drop for ProcThreadAttributeList {
    fn drop(&mut self) {
        // SAFETY: the list was initialised in `with_capacity` and is deleted
        // exactly once, here.
        unsafe { DeleteProcThreadAttributeList(self.as_mut_ptr()) };
    }
}
