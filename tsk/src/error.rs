//! Errors reported by libtsk.

use std::fmt;

use tsk_sys as sys;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// The TSK layer an error comes from (upper byte of the TSK error number).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    Aux,
    Image,
    VolumeSystem,
    FileSystem,
    HashDb,
    Auto,
    Pool,
    /// Invalid argument detected on the Rust side (e.g. a NUL byte in a path)
    InvalidInput,
    /// Error returned by a Rust callback or [`crate::ImageSource`]
    Io,
    Other,
}

/// An error reported by libtsk, or by these bindings before calling it.
#[derive(Debug, Clone)]
pub struct Error {
    kind: ErrorKind,
    code: u32,
    message: String,
}

impl Error {
    /// Takes the current thread's TSK error and resets it.
    pub(crate) fn last() -> Self {
        // SAFETY: TSK keeps the error state per thread; the strings are
        // NUL-terminated buffers inside that state
        unsafe {
            let code = sys::tsk_error_get_errno();
            let text = sys::tsk_error_get();
            let message = if text.is_null() {
                String::from("unknown TSK error")
            } else {
                std::ffi::CStr::from_ptr(text).to_string_lossy().trim().to_owned()
            };
            sys::tsk_error_reset();
            Error { kind: kind_of(code), code, message }
        }
    }

    pub(crate) fn invalid_input(message: impl Into<String>) -> Self {
        Error { kind: ErrorKind::InvalidInput, code: 0, message: message.into() }
    }

    pub(crate) fn io(error: std::io::Error) -> Self {
        Error { kind: ErrorKind::Io, code: 0, message: error.to_string() }
    }

    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// The TSK error number (`TSK_ERR_*`), 0 for errors raised by these bindings.
    pub fn code(&self) -> u32 {
        self.code
    }

    pub fn message(&self) -> &str {
        &self.message
    }
}

fn kind_of(code: u32) -> ErrorKind {
    match code & !sys::TSK_ERR_MASK {
        sys::TSK_ERR_AUX => ErrorKind::Aux,
        sys::TSK_ERR_IMG => ErrorKind::Image,
        sys::TSK_ERR_VS => ErrorKind::VolumeSystem,
        sys::TSK_ERR_FS => ErrorKind::FileSystem,
        sys::TSK_ERR_HDB => ErrorKind::HashDb,
        sys::TSK_ERR_AUTO => ErrorKind::Auto,
        sys::TSK_ERR_POOL => ErrorKind::Pool,
        _ => ErrorKind::Other,
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl From<Error> for std::io::Error {
    fn from(error: Error) -> Self {
        std::io::Error::other(error)
    }
}

/// Clears a stale error of this thread before a TSK call, so that a failure
/// is not reported with an old message.
pub(crate) fn reset() {
    // SAFETY: only touches this thread's error state
    unsafe { sys::tsk_error_reset() };
}

/// Checks the result of a TSK function returning a pointer.
pub(crate) fn check_ptr<T>(ptr: *mut T) -> Result<std::ptr::NonNull<T>> {
    std::ptr::NonNull::new(ptr).ok_or_else(Error::last)
}

/// Checks the result of a TSK function returning 0 on success and 1 on error.
pub(crate) fn check_u8(ret: u8) -> Result<()> {
    if ret == 0 { Ok(()) } else { Err(Error::last()) }
}

/// Checks the result of a TSK read function returning -1 on error.
pub(crate) fn check_len(ret: isize) -> Result<usize> {
    usize::try_from(ret).map_err(|_| Error::last())
}
