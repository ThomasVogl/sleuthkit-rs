//! Hash databases (NSRL, md5sum, EnCase, HashKeeper, TSK SQLite).

use std::ffi::{c_char, c_void};
use std::path::{Path, PathBuf};
use std::ptr::NonNull;

use tsk_sys as sys;

use crate::error::{self, Error, Result};
use crate::util::{Callback, Walk, c_str, c_string, type_id, wide_path, wide_str, wide_to_string};

type_id! {
    /// Hash algorithm (`TSK_HDB_HTYPE_ENUM`).
    HashType: sys::TSK_HDB_HTYPE_ENUM {
        MD5 = sys::TSK_HDB_HTYPE_MD5_ID;
        SHA1 = sys::TSK_HDB_HTYPE_SHA1_ID;
        SHA2_256 = sys::TSK_HDB_HTYPE_SHA2_256_ID;
    }
}

impl std::fmt::Debug for HashType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = match *self {
            HashType::MD5 => "MD5",
            HashType::SHA1 => "SHA1",
            HashType::SHA2_256 => "SHA2_256",
            _ => "?",
        };
        write!(f, "HashType({name})")
    }
}

/// An open hash database.
pub struct HashDb {
    ptr: NonNull<sys::TSK_HDB_INFO>,
}

// SAFETY: TSK serializes lookups with the database lock
unsafe impl Send for HashDb {}
unsafe impl Sync for HashDb {}

impl HashDb {
    /// Opens a hash database (the format is detected). Text databases need
    /// an index for lookups, see [`Self::make_index`].
    pub fn open(path: impl AsRef<Path>) -> Result<Self> {
        Self::open_with(path, false)
    }

    /// With `index_only` only the index file (`*-md5.idx`) is used, the
    /// database itself may be missing.
    pub fn open_with(path: impl AsRef<Path>, index_only: bool) -> Result<Self> {
        let mut path = wide_path(path.as_ref())?;
        let flags = if index_only { sys::TSK_HDB_OPEN_IDXONLY } else { sys::TSK_HDB_OPEN_NONE };
        error::reset();
        // SAFETY: NUL-terminated path; TSK copies it
        let ptr = unsafe { sys::tsk_hdb_open(path.as_mut_ptr(), flags) };
        Ok(HashDb { ptr: error::check_ptr(ptr)? })
    }

    /// Creates an empty TSK SQLite hash database (which accepts new entries).
    pub fn create(path: impl AsRef<Path>) -> Result<Self> {
        let mut wide = wide_path(path.as_ref())?;
        error::reset();
        // SAFETY: NUL-terminated path
        error::check_u8(unsafe { sys::tsk_hdb_create(wide.as_mut_ptr()) })?;
        Self::open(path)
    }

    pub fn as_ptr(&self) -> *mut sys::TSK_HDB_INFO {
        self.ptr.as_ptr()
    }

    pub fn display_name(&self) -> String {
        // SAFETY: string owned by the database
        unsafe { c_str(sys::tsk_hdb_get_display_name(self.as_ptr())) }.into_owned()
    }

    pub fn db_path(&self) -> PathBuf {
        // SAFETY: string owned by the database
        PathBuf::from(unsafe { wide_to_string(sys::tsk_hdb_get_db_path(self.as_ptr())) })
    }

    /// Database format (`TSK_HDB_DBTYPE_ENUM`).
    pub fn db_type(&self) -> sys::TSK_HDB_DBTYPE_ENUM {
        // SAFETY: valid database
        unsafe { self.ptr.as_ref() }.db_type
    }

    pub fn is_index_only(&self) -> bool {
        // SAFETY: valid database
        unsafe { sys::tsk_hdb_is_idx_only(self.as_ptr()) != 0 }
    }

    /// True for text databases that are looked up through a separate index.
    pub fn uses_external_index(&self) -> bool {
        // SAFETY: valid database
        unsafe { sys::tsk_hdb_uses_external_indexes(self.as_ptr()) != 0 }
    }

    pub fn has_index(&self, hash_type: HashType) -> bool {
        // SAFETY: valid database
        let ret = unsafe { sys::tsk_hdb_has_idx(self.as_ptr(), hash_type.0) != 0 };
        error::reset();
        ret
    }

    pub fn index_path(&self, hash_type: HashType) -> Option<PathBuf> {
        error::reset();
        // SAFETY: string owned by the database or NULL
        let ptr = unsafe { sys::tsk_hdb_get_idx_path(self.as_ptr(), hash_type.0) };
        error::reset();
        (!ptr.is_null()).then(|| PathBuf::from(unsafe { wide_to_string(ptr) }))
    }

    /// Creates the index of a text database. `index_type` as for
    /// `hfind -i`: "nsrl-md5", "nsrl-sha1", "md5sum", "encase", "hk".
    pub fn make_index(&self, index_type: &str) -> Result<()> {
        let mut index_type = wide_str(index_type)?;
        error::reset();
        // SAFETY: NUL-terminated string
        error::check_u8(unsafe { sys::tsk_hdb_make_index(self.as_ptr(), index_type.as_mut_ptr()) })
    }

    pub fn open_index(&self, hash_type: HashType) -> Result<()> {
        error::reset();
        // SAFETY: valid database
        error::check_u8(unsafe { sys::tsk_hdb_open_idx(self.as_ptr(), hash_type.0) })
    }

    /// Looks up a hash given as hex string (MD5, SHA-1 or SHA-256).
    pub fn contains(&self, hash: &str) -> Result<bool> {
        let hash = c_string(hash)?;
        error::reset();
        // SAFETY: no callback with the QUICK flag
        let ret = unsafe {
            sys::tsk_hdb_lookup_str(self.as_ptr(), hash.as_ptr(), sys::TSK_HDB_FLAG_QUICK, None, std::ptr::null_mut())
        };
        lookup_result(ret)
    }

    /// Looks up a hash given as bytes.
    pub fn contains_raw(&self, hash: &[u8]) -> Result<bool> {
        let len = u8::try_from(hash.len()).map_err(|_| Error::invalid_input("hash too long"))?;
        let mut hash = hash.to_vec();
        error::reset();
        // SAFETY: TSK reads len bytes
        let ret = unsafe {
            sys::tsk_hdb_lookup_raw(self.as_ptr(), hash.as_mut_ptr(), len, sys::TSK_HDB_FLAG_QUICK, None, std::ptr::null_mut())
        };
        lookup_result(ret)
    }

    /// Looks up a hash and calls `f` with the hash and the file name of each
    /// matching entry (names are only stored by some formats).
    pub fn lookup<F: FnMut(&str, &str) -> Walk>(&self, hash: &str, f: F) -> Result<bool> {
        unsafe extern "C" fn trampoline<F: FnMut(&str, &str) -> Walk>(
            _hdb: *mut sys::TSK_HDB_INFO,
            hash: *const c_char,
            name: *const c_char,
            ptr: *mut c_void,
        ) -> sys::TSK_WALK_RET_ENUM {
            // SAFETY: valid strings for the duration of the call; ptr is our Callback
            unsafe {
                let hash = c_str(hash);
                let name = c_str(name);
                Callback::<F>::invoke(ptr, |f| f(&hash, &name))
            }
        }
        let hash = c_string(hash)?;
        let mut cb = Callback::new(f);
        error::reset();
        // SAFETY: the callback state outlives the call
        let ret = unsafe {
            sys::tsk_hdb_lookup_str(self.as_ptr(), hash.as_ptr(), sys::TSK_HDB_FLAG_EXT, Some(trampoline::<F>), cb.as_ptr())
        };
        cb.finish(0)?;
        lookup_result(ret)
    }

    /// True if entries can be added (TSK SQLite databases).
    pub fn accepts_updates(&self) -> bool {
        // SAFETY: valid database
        unsafe { sys::tsk_hdb_accepts_updates(self.as_ptr()) != 0 }
    }

    /// Adds an entry; hashes are hex strings, at least one must be given.
    pub fn add_entry(
        &self,
        file_name: Option<&str>,
        md5: Option<&str>,
        sha1: Option<&str>,
        sha256: Option<&str>,
        comment: Option<&str>,
    ) -> Result<()> {
        let args = [file_name, md5, sha1, sha256, comment].map(|s| s.map(c_string).transpose());
        let [file_name, md5, sha1, sha256, comment] = args;
        let (file_name, md5, sha1, sha256, comment) = (file_name?, md5?, sha1?, sha256?, comment?);
        let ptr = |s: &Option<std::ffi::CString>| s.as_ref().map_or(std::ptr::null(), |s| s.as_ptr());
        error::reset();
        // SAFETY: NULL or NUL-terminated strings
        let ret = unsafe {
            sys::tsk_hdb_add_entry(self.as_ptr(), ptr(&file_name), ptr(&md5), ptr(&sha1), ptr(&sha256), ptr(&comment))
        };
        error::check_u8(ret)
    }

    pub fn begin_transaction(&self) -> Result<()> {
        error::reset();
        // SAFETY: valid database
        error::check_u8(unsafe { sys::tsk_hdb_begin_transaction(self.as_ptr()) })
    }

    pub fn commit_transaction(&self) -> Result<()> {
        error::reset();
        // SAFETY: valid database
        error::check_u8(unsafe { sys::tsk_hdb_commit_transaction(self.as_ptr()) })
    }

    pub fn rollback_transaction(&self) -> Result<()> {
        error::reset();
        // SAFETY: valid database
        error::check_u8(unsafe { sys::tsk_hdb_rollback_transaction(self.as_ptr()) })
    }
}

fn lookup_result(ret: i8) -> Result<bool> {
    match ret {
        0 => Ok(false),
        r if r > 0 => Ok(true),
        _ => Err(Error::last()),
    }
}

impl Drop for HashDb {
    fn drop(&mut self) {
        // SAFETY: open and owned by self
        unsafe { sys::tsk_hdb_close(self.as_ptr()) };
    }
}

impl std::fmt::Debug for HashDb {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HashDb").field("name", &self.display_name()).field("path", &self.db_path()).finish()
    }
}
