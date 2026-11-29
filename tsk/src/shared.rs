//! File systems that keep their image alive instead of borrowing it.
//!
//! [`FileSystem`] borrows the image (and, for pool volumes, the pool) it was
//! opened from. That is the right default, but it makes handles hard to store,
//! e.g. in a per-thread pool of open file systems. [`SharedFileSystem`] holds
//! the image through an [`Arc`] and owns the pool, and lends the file system
//! out only for the duration of a borrow of itself.

use std::sync::Arc;

use crate::error::Result;
use crate::fs::{FileSystem, FsType};
use crate::img::Image;
use crate::pool::{Pool, PoolType, PoolVolume};

/// A file system that keeps its image (and pool) alive.
///
/// ```no_run
/// use std::sync::Arc;
/// use tsk::{FsType, Image, SharedFileSystem};
///
/// let image = Arc::new(Image::open("disk.E01")?);
/// let fs = SharedFileSystem::open(image, 1_048_576, FsType::DETECT, None)?;
/// std::thread::spawn(move || {
///     let file = fs.get().open_file("/hello.txt").unwrap();
///     println!("{} bytes", file.size());
/// });
/// # Ok::<(), tsk::Error>(())
/// ```
pub struct SharedFileSystem {
    // Fields are dropped in declaration order: the file system is closed
    // before the pool it reads through, and both before the image.
    fs: FileSystem<'static>,
    pool: Option<Box<Pool<'static>>>,
    image: Arc<Image>,
}

impl SharedFileSystem {
    /// Opens the file system at a byte offset of the image, like
    /// [`FileSystem::open_with`]. For a partition, pass its byte offset.
    pub fn open(image: Arc<Image>, offset: u64, fs_type: FsType, password: Option<&str>) -> Result<Self> {
        let fs = FileSystem::open_with(static_image(&image), offset, fs_type, password)?;
        Ok(SharedFileSystem { fs, pool: None, image })
    }

    /// Opens the file system of a pool volume (APFS, LVM). The pool at
    /// `pool_offset` stays open as long as the file system.
    pub fn open_pool_volume(
        image: Arc<Image>,
        pool_offset: u64,
        pool_type: PoolType,
        volume: &PoolVolume,
        fs_type: FsType,
        password: Option<&str>,
    ) -> Result<Self> {
        let pool = Box::new(Pool::open(static_image(&image), pool_offset, pool_type)?);
        // SAFETY: the box keeps the pool at a stable address, and `pool` is
        // declared after `fs`, so the file system is closed first.
        let pool_ref: &'static Pool<'static> = unsafe { &*(&*pool as *const Pool<'static>) };
        let fs = pool_ref.open_fs(volume, fs_type, password)?;
        Ok(SharedFileSystem { fs, pool: Some(pool), image })
    }

    /// The file system, for as long as `self` is borrowed.
    pub fn get(&self) -> &FileSystem<'_> {
        &self.fs
    }

    /// The image the file system was opened from.
    pub fn image(&self) -> &Arc<Image> {
        &self.image
    }

    /// The pool, for file systems of pool volumes.
    pub fn pool(&self) -> Option<&Pool<'_>> {
        self.pool.as_deref()
    }
}

/// Extends the lifetime of the image behind an `Arc` to `'static`.
fn static_image(image: &Arc<Image>) -> &'static Image {
    // SAFETY: every `SharedFileSystem` keeps the `Arc` until its file system
    // and pool are closed (field order), so the image outlives every handle
    // created from this reference. Handles are only lent out with the
    // lifetime of a borrow of the `SharedFileSystem`.
    unsafe { &*Arc::as_ptr(image) }
}

impl std::fmt::Debug for SharedFileSystem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SharedFileSystem")
            .field("fs", &self.fs)
            .field("pool_volume", &self.pool.is_some())
            .finish()
    }
}
