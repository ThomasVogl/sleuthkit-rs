//! File systems.

mod dir;
mod file;

use std::ffi::{c_char, c_void};
use std::marker::PhantomData;
use std::ptr::NonNull;

use tsk_sys as sys;

use crate::error::{self, Error, Result};
use crate::img::Image;
use crate::pool::Pool;
use crate::util::{Callback, Walk, c_str, c_string, flags, type_id};
use crate::vs::Partition;

pub use dir::Dir;
pub use file::{
    AttrFlags, AttrType, Attribute, File, FileBlock, FileReader, FileWalkFlags, Meta, MetaName, MetaType, Name,
    NameFlags, NameType, NtfsFileNameTimes, ReadFlags, Run, RunFlags, Timestamp,
};

type_id! {
    /// File system type (`TSK_FS_TYPE_ENUM`). The `*_DETECT` values are masks
    /// used when opening; an open file system reports its exact type.
    FsType: sys::TSK_FS_TYPE_ENUM {
        DETECT = sys::TSK_FS_TYPE_DETECT;
        NTFS = sys::TSK_FS_TYPE_NTFS;
        FAT12 = sys::TSK_FS_TYPE_FAT12;
        FAT16 = sys::TSK_FS_TYPE_FAT16;
        FAT32 = sys::TSK_FS_TYPE_FAT32;
        EXFAT = sys::TSK_FS_TYPE_EXFAT;
        FAT_DETECT = sys::TSK_FS_TYPE_FAT_DETECT;
        FFS1 = sys::TSK_FS_TYPE_FFS1;
        FFS1B = sys::TSK_FS_TYPE_FFS1B;
        FFS2 = sys::TSK_FS_TYPE_FFS2;
        FFS_DETECT = sys::TSK_FS_TYPE_FFS_DETECT;
        EXT2 = sys::TSK_FS_TYPE_EXT2;
        EXT3 = sys::TSK_FS_TYPE_EXT3;
        EXT4 = sys::TSK_FS_TYPE_EXT4;
        EXT_DETECT = sys::TSK_FS_TYPE_EXT_DETECT;
        SWAP = sys::TSK_FS_TYPE_SWAP;
        RAW = sys::TSK_FS_TYPE_RAW;
        ISO9660 = sys::TSK_FS_TYPE_ISO9660;
        HFS = sys::TSK_FS_TYPE_HFS;
        HFS_LEGACY = sys::TSK_FS_TYPE_HFS_LEGACY;
        HFS_DETECT = sys::TSK_FS_TYPE_HFS_DETECT;
        YAFFS2 = sys::TSK_FS_TYPE_YAFFS2;
        APFS = sys::TSK_FS_TYPE_APFS;
        LOGICAL = sys::TSK_FS_TYPE_LOGICAL;
        UNSUPPORTED = sys::TSK_FS_TYPE_UNSUPP;
    }
}

impl FsType {
    /// Short name such as "ntfs" or "fat32".
    pub fn name(self) -> String {
        // SAFETY: returns a static string or NULL
        unsafe { c_str(sys::tsk_fs_type_toname(self.0)) }.into_owned()
    }

    /// Parses a name as accepted by the TSK tools (`-f`), e.g. "ntfs".
    pub fn from_name(name: &str) -> Option<Self> {
        let name = c_string(name).ok()?;
        // SAFETY: valid C string
        let id = unsafe { sys::tsk_fs_type_toid_utf8(name.as_ptr()) };
        (id != sys::TSK_FS_TYPE_UNSUPP).then_some(Self(id))
    }

    /// Bit mask of the file system types this build supports.
    pub fn supported() -> Self {
        // SAFETY: no arguments
        Self(unsafe { sys::tsk_fs_type_supported() })
    }

    fn is(self, mask: sys::TSK_FS_TYPE_ENUM) -> bool {
        self.0 != sys::TSK_FS_TYPE_UNSUPP && self.0 & mask != 0
    }

    pub fn is_ntfs(self) -> bool {
        self.is(sys::TSK_FS_TYPE_NTFS_DETECT)
    }
    pub fn is_fat(self) -> bool {
        self.is(sys::TSK_FS_TYPE_FAT_DETECT)
    }
    pub fn is_ext(self) -> bool {
        self.is(sys::TSK_FS_TYPE_EXT_DETECT)
    }
    pub fn is_ffs(self) -> bool {
        self.is(sys::TSK_FS_TYPE_FFS_DETECT)
    }
    pub fn is_hfs(self) -> bool {
        self.is(sys::TSK_FS_TYPE_HFS_DETECT)
    }
    pub fn is_iso9660(self) -> bool {
        self.is(sys::TSK_FS_TYPE_ISO9660_DETECT)
    }
    pub fn is_apfs(self) -> bool {
        self.is(sys::TSK_FS_TYPE_APFS_DETECT)
    }
    pub fn is_yaffs2(self) -> bool {
        self.is(sys::TSK_FS_TYPE_YAFFS2_DETECT)
    }
}

impl std::fmt::Debug for FsType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "FsType({})", self.name())
    }
}

flags! {
    /// File system flags (`TSK_FS_INFO_FLAG_ENUM`).
    FsFlags: sys::TSK_FS_INFO_FLAG_ENUM {
        /// Metadata entries have sequence numbers (NTFS)
        HAVE_SEQ = sys::TSK_FS_INFO_FLAG_HAVE_SEQ;
        /// Timestamps have nanosecond resolution
        HAVE_NANOSEC = sys::TSK_FS_INFO_FLAG_HAVE_NANOSEC;
        /// The volume is encrypted (e.g. BitLocker)
        ENCRYPTED = sys::TSK_FS_INFO_FLAG_ENCRYPTED;
    }
}

flags! {
    /// Allocation status of a data unit (`TSK_FS_BLOCK_FLAG_ENUM`).
    BlockFlags: sys::TSK_FS_BLOCK_FLAG_ENUM {
        ALLOC = sys::TSK_FS_BLOCK_FLAG_ALLOC;
        UNALLOC = sys::TSK_FS_BLOCK_FLAG_UNALLOC;
        /// Holds file content
        CONT = sys::TSK_FS_BLOCK_FLAG_CONT;
        /// Holds file system metadata
        META = sys::TSK_FS_BLOCK_FLAG_META;
        BAD = sys::TSK_FS_BLOCK_FLAG_BAD;
        /// Data read from disk as is
        RAW = sys::TSK_FS_BLOCK_FLAG_RAW;
        SPARSE = sys::TSK_FS_BLOCK_FLAG_SPARSE;
        /// Decompressed data (no disk address)
        COMP = sys::TSK_FS_BLOCK_FLAG_COMP;
        /// Resident data (stored in the metadata entry)
        RES = sys::TSK_FS_BLOCK_FLAG_RES;
        /// Only the address is valid, no content was read
        AONLY = sys::TSK_FS_BLOCK_FLAG_AONLY;
    }
}

flags! {
    /// Selects the blocks of [`FileSystem::block_walk`]
    /// (`TSK_FS_BLOCK_WALK_FLAG_ENUM`).
    BlockWalkFlags: sys::TSK_FS_BLOCK_WALK_FLAG_ENUM {
        ALLOC = sys::TSK_FS_BLOCK_WALK_FLAG_ALLOC;
        UNALLOC = sys::TSK_FS_BLOCK_WALK_FLAG_UNALLOC;
        CONT = sys::TSK_FS_BLOCK_WALK_FLAG_CONT;
        META = sys::TSK_FS_BLOCK_WALK_FLAG_META;
        /// Do not read the block content
        AONLY = sys::TSK_FS_BLOCK_WALK_FLAG_AONLY;
    }
}

flags! {
    /// Metadata entry flags (`TSK_FS_META_FLAG_ENUM`); also selects the
    /// entries of [`FileSystem::meta_walk`].
    MetaFlags: sys::TSK_FS_META_FLAG_ENUM {
        ALLOC = sys::TSK_FS_META_FLAG_ALLOC;
        UNALLOC = sys::TSK_FS_META_FLAG_UNALLOC;
        /// Has been allocated at some point
        USED = sys::TSK_FS_META_FLAG_USED;
        /// Has never been allocated
        UNUSED = sys::TSK_FS_META_FLAG_UNUSED;
        COMP = sys::TSK_FS_META_FLAG_COMP;
        /// Unallocated and not referenced by a file name
        ORPHAN = sys::TSK_FS_META_FLAG_ORPHAN;
    }
}

flags! {
    /// Selects the names of [`FileSystem::dir_walk`] (`TSK_FS_DIR_WALK_FLAG_ENUM`).
    DirWalkFlags: sys::TSK_FS_DIR_WALK_FLAG_ENUM {
        ALLOC = sys::TSK_FS_DIR_WALK_FLAG_ALLOC;
        UNALLOC = sys::TSK_FS_DIR_WALK_FLAG_UNALLOC;
        RECURSE = sys::TSK_FS_DIR_WALK_FLAG_RECURSE;
        /// Skip the virtual $OrphanFiles directory
        NOORPHAN = sys::TSK_FS_DIR_WALK_FLAG_NOORPHAN;
    }
}

/// A data unit passed to [`FileSystem::block_walk`].
#[derive(Debug)]
pub struct Block<'a> {
    pub addr: u64,
    pub flags: BlockFlags,
    /// Content, empty with [`BlockWalkFlags::AONLY`]
    pub data: &'a [u8],
}

/// An open file system. It borrows the image, partition or pool it was
/// opened from.
pub struct FileSystem<'a> {
    ptr: NonNull<sys::TSK_FS_INFO>,
    /// Image owned by the file system (pool volumes); dropped after `ptr` is closed
    image: Option<Image>,
    _owner: PhantomData<&'a Image>,
}

// SAFETY: TSK guards the shared state of TSK_FS_INFO (caches, orphan
// directory, named-inode list) with its own locks; Autopsy relies on the same
unsafe impl Send for FileSystem<'_> {}
unsafe impl Sync for FileSystem<'_> {}

impl<'a> FileSystem<'a> {
    /// Opens the file system at a byte offset of the image, detecting its type.
    pub fn open(image: &'a Image, offset: u64) -> Result<Self> {
        Self::open_with(image, offset, FsType::DETECT, None)
    }

    /// Opens a file system of the given type (or a `*_DETECT` mask). The
    /// `password` unlocks encrypted volumes (BitLocker recovery key or
    /// password).
    pub fn open_with(image: &'a Image, offset: u64, fs_type: FsType, password: Option<&str>) -> Result<Self> {
        let offset = i64::try_from(offset).map_err(|_| Error::invalid_input("offset too large"))?;
        let password = password.map(c_string).transpose()?;
        error::reset();
        // SAFETY: the image outlives the file system
        let ptr = unsafe {
            match &password {
                Some(pw) => sys::tsk_fs_open_img_decrypt(image.as_ptr(), offset, fs_type.0, pw.as_ptr()),
                None => sys::tsk_fs_open_img(image.as_ptr(), offset, fs_type.0),
            }
        };
        Self::from_ptr(ptr)
    }

    pub(crate) fn open_partition(partition: Partition<'a>, fs_type: FsType, password: Option<&str>) -> Result<Self> {
        let password = password.map(c_string).transpose()?;
        error::reset();
        // SAFETY: the partition outlives the file system
        let ptr = unsafe {
            match &password {
                Some(pw) => sys::tsk_fs_open_vol_decrypt(partition.as_ptr(), fs_type.0, pw.as_ptr()),
                None => sys::tsk_fs_open_vol(partition.as_ptr(), fs_type.0),
            }
        };
        Self::from_ptr(ptr)
    }

    /// Opens the file system of a pool volume through the volume's image, as
    /// TskAuto does (libtsk declares tsk_fs_open_pool but does not implement it).
    pub(crate) fn open_pool(pool: &'a Pool<'_>, block: u64, fs_type: FsType, password: Option<&str>) -> Result<Self> {
        let image = pool.volume_image_at(block)?.into_inner();
        let password = password.map(c_string).transpose()?;
        error::reset();
        // SAFETY: the volume image is kept in the file system and closed after it
        let ptr = unsafe {
            match &password {
                Some(pw) => sys::tsk_fs_open_img_decrypt(image.as_ptr(), 0, fs_type.0, pw.as_ptr()),
                None => sys::tsk_fs_open_img(image.as_ptr(), 0, fs_type.0),
            }
        };
        let mut fs = Self::from_ptr(ptr)?;
        fs.image = Some(image);
        Ok(fs)
    }

    /// Opens the file system of a partition with an explicit type or password.
    pub fn open_partition_with(partition: Partition<'a>, fs_type: FsType, password: Option<&str>) -> Result<Self> {
        Self::open_partition(partition, fs_type, password)
    }

    fn from_ptr(ptr: *mut sys::TSK_FS_INFO) -> Result<Self> {
        Ok(FileSystem { ptr: error::check_ptr(ptr)?, image: None, _owner: PhantomData })
    }

    pub fn as_ptr(&self) -> *mut sys::TSK_FS_INFO {
        self.ptr.as_ptr()
    }

    fn info(&self) -> &sys::TSK_FS_INFO {
        // SAFETY: valid while self is alive
        unsafe { self.ptr.as_ref() }
    }

    pub fn fs_type(&self) -> FsType {
        FsType(self.info().ftype)
    }

    /// Byte offset of the file system in the image.
    pub fn offset(&self) -> u64 {
        self.info().__bindgen_anon_1.offset as u64
    }

    pub fn block_size(&self) -> u32 {
        self.info().block_size
    }

    /// Size of the device blocks (sectors).
    pub fn dev_block_size(&self) -> u32 {
        self.info().dev_bsize
    }

    pub fn block_count(&self) -> u64 {
        self.info().block_count
    }

    pub fn first_block(&self) -> u64 {
        self.info().first_block
    }

    pub fn last_block(&self) -> u64 {
        self.info().last_block
    }

    /// Last block that is actually in the image (smaller than
    /// [`Self::last_block`] for truncated images).
    pub fn last_block_actual(&self) -> u64 {
        self.info().last_block_act
    }

    pub fn inode_count(&self) -> u64 {
        self.info().inum_count
    }

    pub fn root_inode(&self) -> u64 {
        self.info().root_inum
    }

    pub fn first_inode(&self) -> u64 {
        self.info().first_inum
    }

    pub fn last_inode(&self) -> u64 {
        self.info().last_inum
    }

    /// Metadata address of the journal (ext3/4), if any.
    pub fn journal_inode(&self) -> Option<u64> {
        let inum = self.info().journ_inum;
        (inum != 0).then_some(inum)
    }

    /// Name of a data unit in this file system ("Cluster", "Block", ...).
    pub fn data_unit_name(&self) -> String {
        // SAFETY: static string owned by the file system
        unsafe { c_str(self.info().duname) }.into_owned()
    }

    pub fn flags(&self) -> FsFlags {
        FsFlags(self.info().flags)
    }

    /// File system ID / volume serial number, as stored on disk.
    pub fn id(&self) -> &[u8] {
        let info = self.info();
        &info.fs_id[..info.fs_id_used.min(info.fs_id.len())]
    }

    pub fn is_big_endian(&self) -> bool {
        self.info().endian == sys::TSK_BIG_ENDIAN
    }

    pub fn is_encrypted(&self) -> bool {
        self.flags().contains(FsFlags::ENCRYPTED)
    }

    /// Description of the volume encryption, e.g. "BitLocker".
    pub fn encryption_description(&self) -> String {
        let mut buf = [0 as c_char; 1024];
        // SAFETY: buf is NUL-terminated by TSK within its length
        unsafe {
            sys::tsk_fs_get_encryption_description(self.as_ptr(), buf.as_mut_ptr(), buf.len());
            c_str(buf.as_ptr()).into_owned()
        }
    }

    /// Reads at a byte offset relative to the start of the file system
    /// (decrypted for encrypted volumes).
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        error::reset();
        // SAFETY: buf is valid for buf.len() bytes
        let ret = unsafe { sys::tsk_fs_read(self.as_ptr(), offset as i64, buf.as_mut_ptr() as *mut c_char, buf.len()) };
        error::check_len(ret)
    }

    /// Reads data units starting at `addr`; `buf.len()` must be a multiple
    /// of the block size.
    pub fn read_block(&self, addr: u64, buf: &mut [u8]) -> Result<usize> {
        error::reset();
        // SAFETY: buf is valid for buf.len() bytes
        let ret = unsafe { sys::tsk_fs_read_block(self.as_ptr(), addr, buf.as_mut_ptr() as *mut c_char, buf.len()) };
        error::check_len(ret)
    }

    /// Allocation status of a data unit.
    pub fn block_flags(&self, addr: u64) -> Result<BlockFlags> {
        if addr > self.last_block() {
            return Err(Error::invalid_input(format!("block {addr} is past the last block {}", self.last_block())));
        }
        let getflags = self.info().block_getflags.ok_or_else(|| Error::invalid_input("no block_getflags"))?;
        error::reset();
        // SAFETY: valid address of this file system
        Ok(BlockFlags(unsafe { getflags(self.as_ptr(), addr) }))
    }

    /// Calls `f` for each data unit in `start..=end` that matches `flags`.
    /// Use [`BlockWalkFlags::UNALLOC`] to process unallocated space.
    pub fn block_walk<F: FnMut(&Block<'_>) -> Walk>(
        &self,
        start: u64,
        end: u64,
        flags: BlockWalkFlags,
        f: F,
    ) -> Result<()> {
        unsafe extern "C" fn trampoline<F: FnMut(&Block<'_>) -> Walk>(
            block: *const sys::TSK_FS_BLOCK,
            ptr: *mut c_void,
        ) -> sys::TSK_WALK_RET_ENUM {
            // SAFETY: TSK passes a valid block; ptr is our Callback
            unsafe {
                let block = &*block;
                let flags = BlockFlags(block.flags);
                let data = if block.buf.is_null() || flags.contains(BlockFlags::AONLY) {
                    &[][..]
                } else {
                    let size = (*block.fs_info).block_size as usize;
                    std::slice::from_raw_parts(block.buf as *const u8, size)
                };
                Callback::<F>::invoke(ptr, |f| f(&Block { addr: block.addr, flags, data }))
            }
        }
        let mut cb = Callback::new(f);
        error::reset();
        // SAFETY: the callback state outlives the call
        let ret = unsafe { sys::tsk_fs_block_walk(self.as_ptr(), start, end, flags.0, Some(trampoline::<F>), cb.as_ptr()) };
        cb.finish(ret)
    }

    /// Calls `f` for each metadata entry in `start..=end` that matches
    /// `flags` (e.g. all deleted MFT entries). The files have no name.
    pub fn meta_walk<F: FnMut(&File<'_>) -> Walk>(&self, start: u64, end: u64, flags: MetaFlags, f: F) -> Result<()> {
        unsafe extern "C" fn trampoline<F: FnMut(&File<'_>) -> Walk>(
            file: *mut sys::TSK_FS_FILE,
            ptr: *mut c_void,
        ) -> sys::TSK_WALK_RET_ENUM {
            // SAFETY: TSK passes a valid file for the duration of the call
            unsafe {
                let Some(file) = File::borrowed(file) else { return sys::TSK_WALK_CONT };
                Callback::<F>::invoke(ptr, |f| f(&file))
            }
        }
        let mut cb = Callback::new(f);
        error::reset();
        // SAFETY: the callback state outlives the call
        let ret = unsafe { sys::tsk_fs_meta_walk(self.as_ptr(), start, end, flags.0, Some(trampoline::<F>), cb.as_ptr()) };
        cb.finish(ret)
    }

    /// Calls `f` for the names in directory `inode` (recursively with
    /// [`DirWalkFlags::RECURSE`]). `f` gets the file and the path of its
    /// parent directory relative to the walk start, ending with "/" (empty
    /// for the start directory).
    pub fn dir_walk<F: FnMut(&File<'_>, &str) -> Walk>(&self, inode: u64, flags: DirWalkFlags, f: F) -> Result<()> {
        unsafe extern "C" fn trampoline<F: FnMut(&File<'_>, &str) -> Walk>(
            file: *mut sys::TSK_FS_FILE,
            path: *const c_char,
            ptr: *mut c_void,
        ) -> sys::TSK_WALK_RET_ENUM {
            // SAFETY: TSK passes a valid file and path for the duration of the call
            unsafe {
                let Some(file) = File::borrowed(file) else { return sys::TSK_WALK_CONT };
                let path = c_str(path);
                Callback::<F>::invoke(ptr, |f| f(&file, &path))
            }
        }
        let mut cb = Callback::new(f);
        error::reset();
        // SAFETY: the callback state outlives the call
        let ret = unsafe { sys::tsk_fs_dir_walk(self.as_ptr(), inode, flags.0, Some(trampoline::<F>), cb.as_ptr()) };
        cb.finish(ret)
    }

    /// Tells libtsk which unallocated metadata entries are reachable by a
    /// name, for callers that walk all directories themselves: opening the
    /// orphan directory ($OrphanFiles) needs this set and otherwise walks
    /// all directories again to build it.
    ///
    /// `addrs` holds the metadata address of every name whose metadata entry
    /// is unallocated, found by walking from the root directory the way
    /// [`dir_walk`](Self::dir_walk) with [`DirWalkFlags::RECURSE`] and
    /// [`DirWalkFlags::NOORPHAN`] does: it enters a directory if name and
    /// metadata both are directories (or the name type is undefined), the
    /// name is allocated or name and metadata both are unallocated, and the
    /// directory is not on the current path. Order and duplicates do not
    /// matter. Call it before opening the orphan directory; it has no effect
    /// once libtsk has the set.
    pub fn set_inum_named(&self, addrs: &[u64]) -> Result<()> {
        error::reset();
        // SAFETY: libtsk copies the addresses
        error::check_u8(unsafe { sys::tsk_fs_dir_set_inum_named(self.as_ptr(), addrs.as_ptr(), addrs.len()) })
    }

    /// Opens a file by its path ("/" separated, UTF-8).
    pub fn open_file(&self, path: &str) -> Result<File<'_>> {
        let path = c_string(path)?;
        error::reset();
        // SAFETY: the file is owned by the returned File
        let ptr = unsafe { sys::tsk_fs_file_open(self.as_ptr(), std::ptr::null_mut(), path.as_ptr()) };
        Ok(unsafe { File::owned(error::check_ptr(ptr)?) })
    }

    /// Opens a file by its metadata address (inode, MFT entry, ...). This
    /// also works for deleted entries; the file has no name then.
    pub fn open_file_meta(&self, inode: u64) -> Result<File<'_>> {
        error::reset();
        // SAFETY: the file is owned by the returned File
        let ptr = unsafe { sys::tsk_fs_file_open_meta(self.as_ptr(), std::ptr::null_mut(), inode) };
        Ok(unsafe { File::owned(error::check_ptr(ptr)?) })
    }

    pub fn open_dir(&self, path: &str) -> Result<Dir<'_>> {
        let path = c_string(path)?;
        error::reset();
        // SAFETY: the directory is owned by the returned Dir
        let ptr = unsafe { sys::tsk_fs_dir_open(self.as_ptr(), path.as_ptr()) };
        Ok(unsafe { Dir::owned(error::check_ptr(ptr)?) })
    }

    pub fn open_dir_meta(&self, inode: u64) -> Result<Dir<'_>> {
        error::reset();
        // SAFETY: the directory is owned by the returned Dir
        let ptr = unsafe { sys::tsk_fs_dir_open_meta(self.as_ptr(), inode) };
        Ok(unsafe { Dir::owned(error::check_ptr(ptr)?) })
    }

    pub fn root_dir(&self) -> Result<Dir<'_>> {
        self.open_dir_meta(self.root_inode())
    }

    /// Metadata address of a path, `None` if it does not exist.
    pub fn path_to_inode(&self, path: &str) -> Result<Option<u64>> {
        let path = c_string(path)?;
        let mut inode = 0;
        error::reset();
        // SAFETY: valid out pointer; no name structure requested
        let ret = unsafe { sys::tsk_fs_path2inum(self.as_ptr(), path.as_ptr(), &mut inode, std::ptr::null_mut()) };
        match ret {
            0 => Ok(Some(inode)),
            1 => Ok(None),
            _ => Err(Error::last()),
        }
    }

    /// Files whose attributes use data unit `addr` (like `ifind -d`).
    /// Returns (metadata address, attribute type, attribute id). Scans all
    /// metadata entries, so this is slow on large file systems.
    pub fn find_block_owners(&self, addr: u64) -> Result<Vec<(u64, AttrType, u16)>> {
        let mut owners = Vec::new();
        let flags = MetaFlags::ALLOC | MetaFlags::UNALLOC;
        self.meta_walk(self.first_inode(), self.last_inode(), flags, |file| {
            for attr in file.attributes() {
                if attr.runs().iter().any(|run| !run.flags.contains(RunFlags::SPARSE) && run.contains(addr))
                    && let Some(meta) = file.meta() {
                        owners.push((meta.addr(), attr.attr_type(), attr.id()));
                    }
            }
            Walk::Continue
        })?;
        Ok(owners)
    }

    /// Paths of the names that point to metadata address `inode` (like
    /// `ffind -a`), including deleted names.
    pub fn find_names(&self, inode: u64) -> Result<Vec<String>> {
        let mut names = Vec::new();
        let flags = DirWalkFlags::ALLOC | DirWalkFlags::UNALLOC | DirWalkFlags::RECURSE;
        self.dir_walk(self.root_inode(), flags, |file, path| {
            if let Some(name) = file.name()
                && name.meta_addr() == inode {
                    names.push(format!("/{path}{}", name.name()));
                }
            Walk::Continue
        })?;
        Ok(names)
    }

    /// The report of the `fsstat` tool: file-system specific details such as
    /// the volume label, serial number, layout and metadata ranges.
    pub fn fsstat_report(&self) -> Result<String> {
        let fsstat = self.info().fsstat.ok_or_else(|| Error::invalid_input("no fsstat"))?;
        // SAFETY: fsstat writes to the given FILE
        crate::util::capture_output(|file| unsafe { fsstat(self.as_ptr(), file) })
    }

    /// The report of the `istat` tool for a metadata entry. `block_limit`
    /// limits the number of listed blocks (0 = all), `time_skew` corrects
    /// times by the given seconds.
    pub fn istat_report(&self, inode: u64, block_limit: u64, time_skew: i32, with_runs: bool) -> Result<String> {
        let istat = self.info().istat.ok_or_else(|| Error::invalid_input("no istat"))?;
        let flags = if with_runs { sys::TSK_FS_ISTAT_RUNLIST } else { sys::TSK_FS_ISTAT_NONE };
        // SAFETY: istat writes to the given FILE
        crate::util::capture_output(|file| unsafe { istat(self.as_ptr(), flags, file, inode, block_limit, time_skew) })
    }
}

impl Drop for FileSystem<'_> {
    fn drop(&mut self) {
        // SAFETY: open and owned by self
        unsafe { sys::tsk_fs_close(self.as_ptr()) };
    }
}

impl std::fmt::Debug for FileSystem<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("FileSystem")
            .field("type", &self.fs_type())
            .field("offset", &self.offset())
            .field("block_size", &self.block_size())
            .field("block_count", &self.block_count())
            .field("inodes", &(self.first_inode()..=self.last_inode()))
            .finish()
    }
}
