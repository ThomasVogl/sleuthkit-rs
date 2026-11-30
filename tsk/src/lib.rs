//! Safe Rust bindings to The Sleuth Kit (libtsk).
//!
//! The layers follow TSK:
//!
//! - [`Image`]: disk images (raw/split, E01, VMDK, VHD, AFF, or any Rust
//!   [`ImageSource`])
//! - [`VolumeSystem`] / [`Partition`]: partition tables (DOS/MBR, GPT, BSD,
//!   Sun, Mac, APFS)
//! - [`Pool`]: volume pools (APFS containers, LVM)
//! - [`FileSystem`]: NTFS, FAT12/16/32, exFAT, ext2/3/4, HFS+, APFS,
//!   ISO9660, UFS, YAFFS2 and more, with [`File`], [`Meta`], [`Name`],
//!   [`Attribute`] and [`Dir`]
//! - [`HashDb`]: hash databases (NSRL, md5sum, EnCase, HashKeeper, SQLite)
//! - [`discover`]: finds all file systems in an image (replacement for the
//!   C++ `TskAuto` class)
//!
//! Handles borrow the object they were opened from, so a file system cannot
//! outlive its image. To store a file system without a lifetime (e.g. in a
//! per-thread handle pool), use [`SharedFileSystem`], which keeps its image
//! alive through an `Arc`. [`Image`], [`VolumeSystem`], [`Pool`] and
//! [`FileSystem`] are `Send + Sync`: TSK protects their shared state with
//! internal locks (it is built with `TSK_MULTITHREAD_LIB`), the same way
//! Autopsy reads files from one file system on several threads. [`File`] and
//! [`Dir`] are `Send` but not `Sync`.

mod util;

pub mod error;
pub mod fs;
pub mod hashdb;
pub mod img;
pub mod pool;
pub mod shared;
pub mod vs;
pub mod walk;

pub use error::{Error, ErrorKind, Result};
pub use fs::{
    AttrFlags, AttrType, Attribute, Block, BlockFlags, BlockWalkFlags, Dir, DirWalkFlags, File, FileBlock, FileReader,
    FileSystem, FileWalkFlags, FsFlags, FsType, Meta, MetaFlags, MetaType, Name, NameFlags, NameType, ReadFlags, Run,
    RunFlags, Timestamp,
};
pub use hashdb::{HashDb, HashType};
pub use img::{Image, ImageSource, ImageType, ReadSeekSource, VerifyResult};
pub use pool::{Pool, PoolType, PoolVolume, PoolVolumeFlags};
pub use shared::SharedFileSystem;
pub use util::Walk;
pub use vs::{Partition, PartitionFlags, VolumeSystem, VsType};
pub use walk::{FsLocation, discover};

/// Version of the linked libtsk, e.g. "4.15.0".
pub fn version() -> &'static str {
    // SAFETY: returns a pointer to a static string
    unsafe { std::ffi::CStr::from_ptr(tsk_sys::tsk_version_get_str()) }.to_str().unwrap_or("")
}

/// Version of the sleuthkit-libtsk package linked, e.g. "4.15.0.3": the
/// libtsk version and the revision of the fork's changes.
pub fn package_version() -> &'static str {
    tsk_sys::PACKAGE_VERSION
}

/// Enables or disables TSK's verbose debug output to stderr.
pub fn set_verbose(verbose: bool) {
    // SAFETY: plain global int, only read by TSK when printing
    unsafe { tsk_sys::tsk_verbose = verbose as i32 };
}
