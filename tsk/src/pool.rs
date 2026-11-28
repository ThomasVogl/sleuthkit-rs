//! Volume pools: APFS containers and LVM.

use std::ffi::c_char;
use std::marker::PhantomData;
use std::ptr::NonNull;

use tsk_sys as sys;

use crate::error::{self, Error, Result};
use crate::fs::{FileSystem, FsType, Run};
use crate::img::{BorrowedImage, Image};
use crate::util::{c_str, flags, type_id};
use crate::vs::Partition;

type_id! {
    /// Pool type (`TSK_POOL_TYPE_ENUM`).
    PoolType: sys::TSK_POOL_TYPE_ENUM {
        DETECT = sys::TSK_POOL_TYPE_DETECT;
        APFS = sys::TSK_POOL_TYPE_APFS;
        LVM = sys::TSK_POOL_TYPE_LVM;
        UNSUPPORTED = sys::TSK_POOL_TYPE_UNSUPP;
    }
}

impl PoolType {
    pub fn name(self) -> String {
        // SAFETY: returns a static string or NULL
        unsafe { c_str(sys::tsk_pool_type_toname(self.0)) }.into_owned()
    }
}

impl std::fmt::Debug for PoolType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PoolType({})", self.name())
    }
}

flags! {
    PoolVolumeFlags: sys::TSK_POOL_VOLUME_FLAGS {
        ENCRYPTED = sys::TSK_POOL_VOLUME_FLAG_ENCRYPTED;
        CASE_SENSITIVE = sys::TSK_POOL_VOLUME_FLAG_CASE_SENSITIVE;
    }
}

/// An open pool. It borrows the image or partition it was opened from.
pub struct Pool<'a> {
    ptr: NonNull<sys::TSK_POOL_INFO>,
    _owner: PhantomData<&'a Image>,
}

// SAFETY: the pool structures are read-only after opening; reads go through
// the (thread-safe) image
unsafe impl Send for Pool<'_> {}
unsafe impl Sync for Pool<'_> {}

impl<'a> Pool<'a> {
    /// Opens a pool at a byte offset of an image.
    pub fn open(image: &'a Image, offset: u64, pool_type: PoolType) -> Result<Self> {
        error::reset();
        // SAFETY: the image outlives the pool
        let ptr = unsafe { sys::tsk_pool_open_img_sing(image.as_ptr(), offset as i64, pool_type.0) };
        Self::from_ptr(ptr)
    }

    /// Opens a pool in a partition.
    pub fn open_partition(partition: Partition<'a>, pool_type: PoolType) -> Result<Self> {
        error::reset();
        // SAFETY: the partition outlives the pool
        let ptr = unsafe { sys::tsk_pool_open_sing(partition.as_ptr(), pool_type.0) };
        Self::from_ptr(ptr)
    }

    fn from_ptr(ptr: *const sys::TSK_POOL_INFO) -> Result<Self> {
        Ok(Pool { ptr: error::check_ptr(ptr as *mut _)?, _owner: PhantomData })
    }

    pub fn as_ptr(&self) -> *const sys::TSK_POOL_INFO {
        self.ptr.as_ptr()
    }

    fn info(&self) -> &sys::TSK_POOL_INFO {
        // SAFETY: valid while self is alive
        unsafe { self.ptr.as_ref() }
    }

    pub fn pool_type(&self) -> PoolType {
        PoolType(self.info().ctype)
    }

    pub fn block_size(&self) -> u32 {
        self.info().block_size
    }

    pub fn block_count(&self) -> u64 {
        self.info().num_blocks
    }

    /// Byte offset of the pool in the image.
    pub fn img_offset(&self) -> u64 {
        self.info().img_offset
    }

    pub fn volumes(&self) -> Vec<PoolVolume> {
        let mut volumes = Vec::new();
        let mut ptr = self.info().vol_list;
        // SAFETY: linked list owned by the pool
        while let Some(vol) = unsafe { ptr.as_ref() } {
            volumes.push(PoolVolume {
                index: vol.index,
                description: unsafe { c_str(vol.desc) }.into_owned(),
                password_hint: (!vol.password_hint.is_null()).then(|| unsafe { c_str(vol.password_hint) }.into_owned()),
                block: vol.block,
                block_count: vol.num_blocks,
                flags: PoolVolumeFlags(vol.flags),
            });
            ptr = vol.next;
        }
        volumes
    }

    /// Opens the file system of a pool volume, e.g. an APFS volume.
    /// Encrypted APFS volumes need the `password`.
    pub fn open_fs(&self, volume: &PoolVolume, fs_type: FsType, password: Option<&str>) -> Result<FileSystem<'_>> {
        FileSystem::open_pool(self, volume.block, fs_type, password)
    }

    /// Image of a pool volume's data (e.g. to hash or carve a volume).
    pub fn volume_image(&self, volume: &PoolVolume) -> Result<BorrowedImage<'_>> {
        self.volume_image_at(volume.block)
    }

    pub(crate) fn volume_image_at(&self, block: u64) -> Result<BorrowedImage<'_>> {
        let get = self.info().get_img_info.ok_or_else(|| Error::invalid_input("pool has no volume images"))?;
        error::reset();
        // SAFETY: returns a new image the caller has to close
        let ptr = unsafe { get(self.as_ptr(), block) };
        // SAFETY: the image is owned by the BorrowedImage, which borrows self
        Ok(unsafe { BorrowedImage::from_raw(error::check_ptr(ptr)?) })
    }

    /// Unallocated block ranges of the pool.
    pub fn unallocated_runs(&self) -> Result<Vec<Run>> {
        error::reset();
        // SAFETY: returns a new run list (NULL on error or if empty)
        let head = unsafe { sys::tsk_pool_unallocated_runs(self.as_ptr()) };
        if head.is_null() {
            // SAFETY: only reads this thread's error state
            return if unsafe { sys::tsk_error_get_errno() } != 0 { Err(Error::last()) } else { Ok(Vec::new()) };
        }
        let runs = unsafe { Run::collect(head) };
        // SAFETY: the list was allocated for us
        unsafe { sys::tsk_fs_attr_run_free(head) };
        Ok(runs)
    }

    /// Reads at a byte offset of the pool.
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        error::reset();
        // SAFETY: tsk_pool_read does not modify the pool, despite the signature
        let ret = unsafe {
            sys::tsk_pool_read(self.as_ptr() as *mut _, offset as i64, buf.as_mut_ptr() as *mut c_char, buf.len())
        };
        error::check_len(ret)
    }
}

impl Drop for Pool<'_> {
    fn drop(&mut self) {
        // SAFETY: open and owned by self
        unsafe { sys::tsk_pool_close(self.as_ptr()) };
    }
}

impl std::fmt::Debug for Pool<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Pool")
            .field("type", &self.pool_type())
            .field("img_offset", &self.img_offset())
            .field("block_size", &self.block_size())
            .field("block_count", &self.block_count())
            .finish()
    }
}

/// A volume in a pool.
#[derive(Debug, Clone)]
pub struct PoolVolume {
    pub index: i32,
    pub description: String,
    pub password_hint: Option<String>,
    /// Block of the volume superblock, identifies the volume in TSK calls
    pub block: u64,
    pub block_count: u64,
    pub flags: PoolVolumeFlags,
}

impl PoolVolume {
    pub fn is_encrypted(&self) -> bool {
        self.flags.contains(PoolVolumeFlags::ENCRYPTED)
    }
}
