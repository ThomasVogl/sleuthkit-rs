//! Directories.

use std::marker::PhantomData;
use std::ptr::NonNull;

use tsk_sys as sys;

use super::{File, FileSystem, Name};
use crate::error::{self, Result};

/// An open directory with its entries (allocated and deleted names).
pub struct Dir<'fs> {
    ptr: NonNull<sys::TSK_FS_DIR>,
    _fs: PhantomData<&'fs FileSystem<'fs>>,
}

// SAFETY: see File
unsafe impl Send for Dir<'_> {}

impl<'fs> Dir<'fs> {
    /// # Safety
    /// `ptr` must be an open directory that is closed only by the returned value.
    pub(crate) unsafe fn owned(ptr: NonNull<sys::TSK_FS_DIR>) -> Self {
        Dir { ptr, _fs: PhantomData }
    }

    pub fn as_ptr(&self) -> *mut sys::TSK_FS_DIR {
        self.ptr.as_ptr()
    }

    /// Metadata address of the directory.
    pub fn addr(&self) -> u64 {
        // SAFETY: valid while self is alive
        unsafe { self.ptr.as_ref() }.addr
    }

    /// The directory itself.
    pub fn file(&self) -> Option<File<'_>> {
        // SAFETY: owned by the directory
        unsafe { File::borrowed(self.ptr.as_ref().fs_file) }
    }

    /// Number of entries.
    pub fn len(&self) -> usize {
        // SAFETY: valid directory
        unsafe { sys::tsk_fs_dir_getsize(self.as_ptr()) }
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    /// Name of an entry without opening its metadata.
    pub fn name(&self, index: usize) -> Option<Name<'_>> {
        // SAFETY: returns NULL for an invalid index; owned by the directory
        let name = unsafe { sys::tsk_fs_dir_get_name(self.as_ptr(), index).as_ref() };
        if name.is_none() {
            error::reset();
        }
        name.map(|name| unsafe { Name::from_raw(name) })
    }

    pub fn names(&self) -> impl Iterator<Item = Name<'_>> {
        (0..self.len()).filter_map(|i| self.name(i))
    }

    /// Opens an entry with name and metadata.
    pub fn get(&self, index: usize) -> Result<File<'fs>> {
        error::reset();
        // SAFETY: returns a new file the caller has to close
        let ptr = unsafe { sys::tsk_fs_dir_get(self.as_ptr(), index) };
        Ok(unsafe { File::owned(error::check_ptr(ptr)?) })
    }

    /// Opens all entries (errors of single entries are skipped).
    pub fn entries(&self) -> impl Iterator<Item = File<'fs>> + '_ {
        (0..self.len()).filter_map(|i| self.get(i).ok())
    }
}

impl Drop for Dir<'_> {
    fn drop(&mut self) {
        // SAFETY: open and owned by self
        unsafe { sys::tsk_fs_dir_close(self.as_ptr()) };
    }
}

impl std::fmt::Debug for Dir<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Dir").field("addr", &self.addr()).field("len", &self.len()).finish()
    }
}
