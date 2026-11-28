//! Helpers for strings, flags and callbacks.

use std::any::Any;
use std::borrow::Cow;
use std::ffi::{CStr, CString, c_char, c_void};
use std::os::windows::ffi::OsStrExt;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::path::Path;

use tsk_sys as sys;

use crate::error::{Error, Result};

/// Return value of walk callbacks.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Walk {
    Continue,
    Stop,
}

impl From<Walk> for sys::TSK_WALK_RET_ENUM {
    fn from(walk: Walk) -> Self {
        match walk {
            Walk::Continue => sys::TSK_WALK_CONT,
            Walk::Stop => sys::TSK_WALK_STOP,
        }
    }
}

/// State passed through the `void *` of a TSK callback: the closure and a
/// panic caught in it, which is resumed once TSK has returned.
pub(crate) struct Callback<F> {
    pub f: F,
    panic: Option<Box<dyn Any + Send>>,
}

impl<F> Callback<F> {
    pub fn new(f: F) -> Self {
        Callback { f, panic: None }
    }

    pub fn as_ptr(&mut self) -> *mut c_void {
        self as *mut Self as *mut c_void
    }

    /// Runs `body` with the callback state, turning a panic into
    /// `TSK_WALK_ERROR` (unwinding through C is not allowed).
    ///
    /// # Safety
    /// `ptr` must come from [`Callback::as_ptr`] of a live `Callback<F>`.
    pub unsafe fn invoke(ptr: *mut c_void, body: impl FnOnce(&mut F) -> Walk) -> sys::TSK_WALK_RET_ENUM {
        // SAFETY: guaranteed by the caller
        let state = unsafe { &mut *(ptr as *mut Self) };
        if state.panic.is_some() {
            return sys::TSK_WALK_ERROR;
        }
        match catch_unwind(AssertUnwindSafe(|| body(&mut state.f))) {
            Ok(walk) => walk.into(),
            Err(panic) => {
                state.panic = Some(panic);
                sys::TSK_WALK_ERROR
            }
        }
    }

    /// Resumes a panic of the closure, or converts the TSK result.
    pub fn finish(self, ret: u8) -> Result<()> {
        if let Some(panic) = self.panic {
            crate::error::reset();
            resume_unwind(panic);
        }
        crate::error::check_u8(ret)
    }
}

/// Defines a newtype over a TSK flag enum with bit operations.
macro_rules! flags {
    ($(#[$meta:meta])* $name:ident: $raw:ty { $($(#[$cmeta:meta])* $konst:ident = $value:expr;)* }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
        pub struct $name(pub $raw);

        impl $name {
            $($(#[$cmeta])* pub const $konst: Self = Self($value as $raw);)*

            pub const fn empty() -> Self {
                Self(0)
            }

            pub const fn bits(self) -> $raw {
                self.0
            }

            pub const fn contains(self, other: Self) -> bool {
                self.0 & other.0 == other.0
            }

            pub const fn intersects(self, other: Self) -> bool {
                self.0 & other.0 != 0
            }
        }

        impl std::ops::BitOr for $name {
            type Output = Self;
            fn bitor(self, rhs: Self) -> Self {
                Self(self.0 | rhs.0)
            }
        }

        impl std::ops::BitOrAssign for $name {
            fn bitor_assign(&mut self, rhs: Self) {
                self.0 |= rhs.0;
            }
        }

        impl std::ops::BitAnd for $name {
            type Output = Self;
            fn bitand(self, rhs: Self) -> Self {
                Self(self.0 & rhs.0)
            }
        }

        impl std::fmt::Debug for $name {
            fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                let mut first = true;
                write!(f, "{}(", stringify!($name))?;
                $(
                    if ($value as $raw) != 0 && self.contains(Self::$konst) {
                        if !first { f.write_str(" | ")?; }
                        f.write_str(stringify!($konst))?;
                        first = false;
                    }
                )*
                if first { write!(f, "{:#x}", self.0)?; }
                f.write_str(")")
            }
        }
    };
}
pub(crate) use flags;

/// Defines a newtype over a TSK type enum with named constants.
macro_rules! type_id {
    ($(#[$meta:meta])* $name:ident: $raw:ty { $($(#[$cmeta:meta])* $konst:ident = $value:expr;)* }) => {
        $(#[$meta])*
        #[derive(Clone, Copy, PartialEq, Eq, Hash, Default)]
        pub struct $name(pub $raw);

        impl $name {
            $($(#[$cmeta])* pub const $konst: Self = Self($value as $raw);)*
        }
    };
}
pub(crate) use type_id;

/// NUL-terminated UTF-16 path for `TSK_TCHAR` arguments.
pub(crate) fn wide_path(path: &Path) -> Result<Vec<u16>> {
    let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
    if wide.contains(&0) {
        return Err(Error::invalid_input(format!("path contains a NUL character: {}", path.display())));
    }
    wide.push(0);
    Ok(wide)
}

pub(crate) fn wide_str(s: &str) -> Result<Vec<u16>> {
    wide_path(Path::new(s))
}

pub(crate) fn c_string(s: &str) -> Result<CString> {
    CString::new(s).map_err(|_| Error::invalid_input(format!("string contains a NUL character: {s:?}")))
}

/// Borrowed bytes of a NUL-terminated C string, empty for NULL.
///
/// # Safety
/// `ptr` must be NULL or point to a NUL-terminated string valid for `'a`.
pub(crate) unsafe fn c_bytes<'a>(ptr: *const c_char) -> &'a [u8] {
    if ptr.is_null() { &[] } else { unsafe { CStr::from_ptr(ptr) }.to_bytes() }
}

/// Like [`c_bytes`], decoded as UTF-8 with replacement characters.
///
/// # Safety
/// See [`c_bytes`].
pub(crate) unsafe fn c_str<'a>(ptr: *const c_char) -> Cow<'a, str> {
    String::from_utf8_lossy(unsafe { c_bytes(ptr) })
}

/// Bytes of a NUL-terminated UTF-16 string converted to a String.
///
/// # Safety
/// `ptr` must be NULL or point to a NUL-terminated UTF-16 string.
pub(crate) unsafe fn wide_to_string(ptr: *const u16) -> String {
    if ptr.is_null() {
        return String::new();
    }
    let mut len = 0;
    // SAFETY: the string is NUL-terminated
    while unsafe { *ptr.add(len) } != 0 {
        len += 1;
    }
    String::from_utf16_lossy(unsafe { std::slice::from_raw_parts(ptr, len) })
}

// libtsk is built with /MD, so it shares the UCRT (heap and FILE streams)
// with Rust's default x86_64-pc-windows-msvc target.
unsafe extern "C" {
    /// The CRT `free`, for memory TSK allocates with `malloc` for the caller.
    pub(crate) fn free(ptr: *mut c_void);
    fn tmpfile() -> *mut sys::FILE;
    fn fclose(file: *mut sys::FILE) -> i32;
    fn fflush(file: *mut sys::FILE) -> i32;
    fn rewind(file: *mut sys::FILE);
    fn fread(buf: *mut c_void, size: usize, count: usize, file: *mut sys::FILE) -> usize;
}

/// Runs a TSK report function that prints to a `FILE *` and returns its
/// output. `f` returns 0 on success, 1 on error.
pub(crate) fn capture_output(f: impl FnOnce(*mut sys::FILE) -> u8) -> Result<String> {
    // SAFETY: plain CRT stream handling; the stream is closed on all paths
    unsafe {
        let file = tmpfile();
        if file.is_null() {
            return Err(Error::io(std::io::Error::last_os_error()));
        }
        crate::error::reset();
        let ret = f(file);
        let result = if ret != 0 {
            Err(Error::last())
        } else {
            fflush(file);
            rewind(file);
            let mut output = Vec::new();
            let mut buf = [0u8; 8192];
            loop {
                let n = fread(buf.as_mut_ptr() as *mut c_void, 1, buf.len(), file);
                if n == 0 {
                    break;
                }
                output.extend_from_slice(&buf[..n]);
            }
            // On Windows tsk_fprintf writes UTF-16 (fwprintf) to the binary stream
            let text = if output.len() % 2 == 0 {
                let units: Vec<u16> = output.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
                String::from_utf16_lossy(&units)
            } else {
                String::from_utf8_lossy(&output).into_owned()
            };
            Ok(text.replace("\r\n", "\n"))
        };
        fclose(file);
        result
    }
}
