//! Files, their metadata, names and attributes.

use std::borrow::Cow;
use std::ffi::{c_char, c_void};
use std::io::{self, Read, Seek, SeekFrom};
use std::marker::PhantomData;
use std::ptr::NonNull;
use std::time::{Duration, SystemTime};

use tsk_sys as sys;

use super::{BlockFlags, FileSystem, FsType, MetaFlags};
use crate::error::{self, Error, Result};
use crate::util::{Callback, Walk, c_bytes, flags, type_id};

type_id! {
    /// Attribute type (`TSK_FS_ATTR_TYPE_ENUM`). NTFS attributes use their
    /// on-disk type codes.
    AttrType: sys::TSK_FS_ATTR_TYPE_ENUM {
        NOT_FOUND = sys::TSK_FS_ATTR_TYPE_NOT_FOUND;
        DEFAULT = sys::TSK_FS_ATTR_TYPE_DEFAULT;
        NTFS_SI = sys::TSK_FS_ATTR_TYPE_NTFS_SI;
        NTFS_ATTRLIST = sys::TSK_FS_ATTR_TYPE_NTFS_ATTRLIST;
        NTFS_FNAME = sys::TSK_FS_ATTR_TYPE_NTFS_FNAME;
        NTFS_OBJID = sys::TSK_FS_ATTR_TYPE_NTFS_OBJID;
        NTFS_SEC = sys::TSK_FS_ATTR_TYPE_NTFS_SEC;
        NTFS_VNAME = sys::TSK_FS_ATTR_TYPE_NTFS_VNAME;
        NTFS_VINFO = sys::TSK_FS_ATTR_TYPE_NTFS_VINFO;
        NTFS_DATA = sys::TSK_FS_ATTR_TYPE_NTFS_DATA;
        NTFS_IDXROOT = sys::TSK_FS_ATTR_TYPE_NTFS_IDXROOT;
        NTFS_IDXALLOC = sys::TSK_FS_ATTR_TYPE_NTFS_IDXALLOC;
        NTFS_BITMAP = sys::TSK_FS_ATTR_TYPE_NTFS_BITMAP;
        NTFS_REPARSE = sys::TSK_FS_ATTR_TYPE_NTFS_REPARSE;
        NTFS_EAINFO = sys::TSK_FS_ATTR_TYPE_NTFS_EAINFO;
        NTFS_EA = sys::TSK_FS_ATTR_TYPE_NTFS_EA;
        NTFS_PROP = sys::TSK_FS_ATTR_TYPE_NTFS_PROP;
        NTFS_LOG = sys::TSK_FS_ATTR_TYPE_NTFS_LOG;
        UNIX_INDIR = sys::TSK_FS_ATTR_TYPE_UNIX_INDIR;
        UNIX_EXTENT = sys::TSK_FS_ATTR_TYPE_UNIX_EXTENT;
        HFS_DATA = sys::TSK_FS_ATTR_TYPE_HFS_DATA;
        HFS_RSRC = sys::TSK_FS_ATTR_TYPE_HFS_RSRC;
        HFS_EXT_ATTR = sys::TSK_FS_ATTR_TYPE_HFS_EXT_ATTR;
        HFS_COMP_REC = sys::TSK_FS_ATTR_TYPE_HFS_COMP_REC;
        APFS_DATA = sys::TSK_FS_ATTR_TYPE_APFS_DATA;
        APFS_RSRC = sys::TSK_FS_ATTR_TYPE_APFS_RSRC;
        APFS_EXT_ATTR = sys::TSK_FS_ATTR_TYPE_APFS_EXT_ATTR;
        APFS_COMP_REC = sys::TSK_FS_ATTR_TYPE_APFS_COMP_REC;
    }
}

impl std::fmt::Debug for AttrType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "AttrType({})", self.0)
    }
}

flags! {
    AttrFlags: sys::TSK_FS_ATTR_FLAG_ENUM {
        INUSE = sys::TSK_FS_ATTR_INUSE;
        NONRES = sys::TSK_FS_ATTR_NONRES;
        RES = sys::TSK_FS_ATTR_RES;
        ENC = sys::TSK_FS_ATTR_ENC;
        COMP = sys::TSK_FS_ATTR_COMP;
        SPARSE = sys::TSK_FS_ATTR_SPARSE;
        /// Recovered from a deleted entry; the data may be overwritten
        RECOVERY = sys::TSK_FS_ATTR_RECOVERY;
    }
}

flags! {
    RunFlags: sys::TSK_FS_ATTR_RUN_FLAG_ENUM {
        /// Placeholder for a run not loaded yet
        FILLER = sys::TSK_FS_ATTR_RUN_FLAG_FILLER;
        SPARSE = sys::TSK_FS_ATTR_RUN_FLAG_SPARSE;
        ENCRYPTED = sys::TSK_FS_ATTR_RUN_FLAG_ENCRYPTED;
    }
}

flags! {
    /// Flags for reading file content (`TSK_FS_FILE_READ_FLAG_ENUM`).
    ReadFlags: sys::TSK_FS_FILE_READ_FLAG_ENUM {
        /// Read the slack space after the end of the file as well
        SLACK = sys::TSK_FS_FILE_READ_FLAG_SLACK;
        /// Ignore the attribute id
        NOID = sys::TSK_FS_FILE_READ_FLAG_NOID;
    }
}

flags! {
    /// Flags for [`File::walk`] (`TSK_FS_FILE_WALK_FLAG_ENUM`).
    FileWalkFlags: sys::TSK_FS_FILE_WALK_FLAG_ENUM {
        /// Include the slack space
        SLACK = sys::TSK_FS_FILE_WALK_FLAG_SLACK;
        NOID = sys::TSK_FS_FILE_WALK_FLAG_NOID;
        /// Only the addresses, no content
        AONLY = sys::TSK_FS_FILE_WALK_FLAG_AONLY;
        /// Skip sparse blocks
        NOSPARSE = sys::TSK_FS_FILE_WALK_FLAG_NOSPARSE;
    }
}

type_id! {
    MetaType: sys::TSK_FS_META_TYPE_ENUM {
        UNDEF = sys::TSK_FS_META_TYPE_UNDEF;
        REG = sys::TSK_FS_META_TYPE_REG;
        DIR = sys::TSK_FS_META_TYPE_DIR;
        FIFO = sys::TSK_FS_META_TYPE_FIFO;
        CHR = sys::TSK_FS_META_TYPE_CHR;
        BLK = sys::TSK_FS_META_TYPE_BLK;
        LNK = sys::TSK_FS_META_TYPE_LNK;
        SHAD = sys::TSK_FS_META_TYPE_SHAD;
        SOCK = sys::TSK_FS_META_TYPE_SOCK;
        WHT = sys::TSK_FS_META_TYPE_WHT;
        VIRT = sys::TSK_FS_META_TYPE_VIRT;
        VIRT_DIR = sys::TSK_FS_META_TYPE_VIRT_DIR;
    }
}

type_id! {
    NameType: sys::TSK_FS_NAME_TYPE_ENUM {
        UNDEF = sys::TSK_FS_NAME_TYPE_UNDEF;
        FIFO = sys::TSK_FS_NAME_TYPE_FIFO;
        CHR = sys::TSK_FS_NAME_TYPE_CHR;
        DIR = sys::TSK_FS_NAME_TYPE_DIR;
        BLK = sys::TSK_FS_NAME_TYPE_BLK;
        REG = sys::TSK_FS_NAME_TYPE_REG;
        LNK = sys::TSK_FS_NAME_TYPE_LNK;
        SOCK = sys::TSK_FS_NAME_TYPE_SOCK;
        SHAD = sys::TSK_FS_NAME_TYPE_SHAD;
        WHT = sys::TSK_FS_NAME_TYPE_WHT;
        VIRT = sys::TSK_FS_NAME_TYPE_VIRT;
        VIRT_DIR = sys::TSK_FS_NAME_TYPE_VIRT_DIR;
    }
}

/// One-letter codes as printed by `fls` ("r", "d", ...).
const TYPE_LETTERS: [&str; 12] = ["-", "p", "c", "d", "b", "r", "l", "s", "h", "w", "v", "V"];

impl MetaType {
    pub fn letter(self) -> &'static str {
        // The meta type order differs from the name type order
        const META: [&str; 12] = ["-", "r", "d", "p", "c", "b", "l", "s", "h", "w", "v", "V"];
        META.get(self.0 as usize).copied().unwrap_or("?")
    }
}

impl NameType {
    pub fn letter(self) -> &'static str {
        TYPE_LETTERS.get(self.0 as usize).copied().unwrap_or("?")
    }
}

impl std::fmt::Debug for MetaType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "MetaType({})", self.letter())
    }
}

impl std::fmt::Debug for NameType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "NameType({})", self.letter())
    }
}

flags! {
    NameFlags: sys::TSK_FS_NAME_FLAG_ENUM {
        ALLOC = sys::TSK_FS_NAME_FLAG_ALLOC;
        UNALLOC = sys::TSK_FS_NAME_FLAG_UNALLOC;
    }
}

/// A timestamp as stored by TSK: seconds since 1970-01-01 UTC plus
/// nanoseconds. Zero means "not set".
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct Timestamp {
    pub secs: i64,
    pub nanos: u32,
}

impl Timestamp {
    fn new(secs: i64, nanos: impl TryInto<u32>) -> Self {
        Timestamp { secs, nanos: nanos.try_into().unwrap_or(0) }
    }

    pub fn is_set(&self) -> bool {
        self.secs != 0 || self.nanos != 0
    }

    pub fn to_system_time(&self) -> Option<SystemTime> {
        if !self.is_set() {
            return None;
        }
        let nanos = Duration::from_nanos(u64::from(self.nanos));
        if self.secs >= 0 {
            SystemTime::UNIX_EPOCH.checked_add(Duration::from_secs(self.secs as u64) + nanos)
        } else {
            SystemTime::UNIX_EPOCH.checked_sub(Duration::from_secs(self.secs.unsigned_abs()))?.checked_add(nanos)
        }
    }
}

/// The timestamps of the NTFS $FILE_NAME attribute.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NtfsFileNameTimes {
    pub created: Timestamp,
    pub modified: Timestamp,
    pub accessed: Timestamp,
    /// MFT entry changed
    pub changed: Timestamp,
    /// Attribute id of the $FILE_NAME the times are from
    pub attr_id: u16,
}

/// A data run: `len` consecutive data units starting at `addr`, holding the
/// attribute data at `offset` (in data units).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Run {
    pub offset: u64,
    pub addr: u64,
    pub len: u64,
    pub flags: RunFlags,
    /// Key/tweak id for encrypted runs (APFS)
    pub crypto_id: u64,
}

impl Run {
    pub fn contains(&self, addr: u64) -> bool {
        addr >= self.addr && addr - self.addr < self.len
    }

    /// # Safety
    /// `head` must be NULL or a valid run list.
    pub(crate) unsafe fn collect(mut head: *const sys::TSK_FS_ATTR_RUN) -> Vec<Run> {
        let mut runs = Vec::new();
        while let Some(run) = unsafe { head.as_ref() } {
            runs.push(Run {
                offset: run.offset,
                addr: run.addr,
                len: run.len,
                flags: RunFlags(run.flags),
                crypto_id: run.crypto_id,
            });
            head = run.next;
        }
        runs
    }
}

/// A data unit of a file passed to [`File::walk`].
#[derive(Debug)]
pub struct FileBlock<'a> {
    /// Byte offset in the file
    pub offset: u64,
    /// Data unit address (0 for sparse, compressed or resident data)
    pub addr: u64,
    /// Content, empty with [`FileWalkFlags::AONLY`]
    pub data: &'a [u8],
    pub flags: BlockFlags,
}

/// A file: a name, a metadata entry, or both. Obtained from
/// [`FileSystem::open_file`], [`super::Dir`] or the walk callbacks.
pub struct File<'fs> {
    ptr: NonNull<sys::TSK_FS_FILE>,
    owned: bool,
    _fs: PhantomData<&'fs FileSystem<'fs>>,
}

// SAFETY: a file may be used from another thread, but not concurrently
// (loading attributes modifies it), hence no Sync
unsafe impl Send for File<'_> {}

impl<'fs> File<'fs> {
    /// # Safety
    /// `ptr` must be an open file that is closed only by the returned value.
    pub(crate) unsafe fn owned(ptr: NonNull<sys::TSK_FS_FILE>) -> Self {
        File { ptr, owned: true, _fs: PhantomData }
    }

    /// # Safety
    /// `ptr` must be NULL or a file that stays valid while the result lives.
    pub(crate) unsafe fn borrowed(ptr: *mut sys::TSK_FS_FILE) -> Option<Self> {
        NonNull::new(ptr).map(|ptr| File { ptr, owned: false, _fs: PhantomData })
    }

    pub fn as_ptr(&self) -> *mut sys::TSK_FS_FILE {
        self.ptr.as_ptr()
    }

    fn raw(&self) -> &sys::TSK_FS_FILE {
        // SAFETY: valid while self is alive
        unsafe { self.ptr.as_ref() }
    }

    pub fn fs_type(&self) -> FsType {
        // SAFETY: fs_info is the open file system of the file
        FsType(unsafe { (*self.raw().fs_info).ftype })
    }

    /// The name, if the file was found through a directory.
    pub fn name(&self) -> Option<Name<'_>> {
        // SAFETY: owned by the file
        unsafe { self.raw().name.as_ref() }.map(|name| Name { name })
    }

    /// The metadata, if the name points to a (still readable) entry.
    pub fn meta(&self) -> Option<Meta<'_>> {
        // SAFETY: owned by the file
        unsafe { self.raw().meta.as_ref() }.map(|meta| Meta { meta, fs_type: self.fs_type() })
    }

    /// Size of the default attribute (the file content).
    pub fn size(&self) -> u64 {
        self.meta().map_or(0, |m| m.size())
    }

    /// Opens the file again by its metadata address, e.g. to keep a file
    /// passed to a walk callback. The name is not kept.
    pub fn reopen(&self) -> Result<File<'fs>> {
        let meta = self.meta().ok_or_else(|| Error::invalid_input("file has no metadata"))?;
        error::reset();
        // SAFETY: the new file is owned by the returned File
        let ptr = unsafe { sys::tsk_fs_file_open_meta(self.raw().fs_info, std::ptr::null_mut(), meta.addr()) };
        Ok(unsafe { File::owned(error::check_ptr(ptr)?) })
    }

    /// Reads the default attribute (file content) at `offset`. Returns 0 at
    /// the end of the file (or of the slack with [`ReadFlags::SLACK`]).
    pub fn read_at(&self, offset: u64, buf: &mut [u8], flags: ReadFlags) -> Result<usize> {
        if buf.is_empty() || (!flags.contains(ReadFlags::SLACK) && offset >= self.size()) {
            return Ok(0);
        }
        error::reset();
        // SAFETY: buf is valid for buf.len() bytes
        let ret = unsafe {
            sys::tsk_fs_file_read(self.as_ptr(), offset as i64, buf.as_mut_ptr() as *mut c_char, buf.len(), flags.0)
        };
        read_result(ret)
    }

    /// Reads an attribute selected by type and id (e.g. an NTFS alternate
    /// data stream).
    pub fn read_attr_at(&self, attr_type: AttrType, id: u16, offset: u64, buf: &mut [u8], flags: ReadFlags) -> Result<usize> {
        error::reset();
        // SAFETY: buf is valid for buf.len() bytes
        let ret = unsafe {
            sys::tsk_fs_file_read_type(
                self.as_ptr(),
                attr_type.0,
                id,
                offset as i64,
                buf.as_mut_ptr() as *mut c_char,
                buf.len(),
                flags.0,
            )
        };
        read_result(ret)
    }

    /// Reads the whole file content.
    pub fn read_to_vec(&self) -> Result<Vec<u8>> {
        let mut data = Vec::new();
        self.reader().read_to_end(&mut data).map_err(Error::io)?;
        Ok(data)
    }

    /// `Read + Seek` over the file content.
    pub fn reader(&self) -> FileReader<'_> {
        FileReader { file: self, attr: None, pos: 0, size: self.size(), flags: ReadFlags::empty() }
    }

    /// The attributes (NTFS: $STANDARD_INFORMATION, $FILE_NAME, $DATA
    /// streams, ...; other file systems usually have one data attribute).
    pub fn attributes(&self) -> Vec<Attribute<'_>> {
        error::reset();
        // SAFETY: loads the attribute list of the file
        let count = unsafe { sys::tsk_fs_file_attr_getsize(self.as_ptr()) };
        if count <= 0 {
            error::reset();
            return Vec::new();
        }
        (0..count)
            .filter_map(|i| {
                // SAFETY: valid index; attributes live as long as the file
                let attr = unsafe { sys::tsk_fs_file_attr_get_idx(self.as_ptr(), i).as_ref() };
                attr.map(|attr| Attribute { attr, file: self })
            })
            .collect()
    }

    /// The default attribute (the content read by [`Self::read_at`]).
    pub fn default_attribute(&self) -> Result<Attribute<'_>> {
        error::reset();
        // SAFETY: attributes live as long as the file
        let attr = unsafe { sys::tsk_fs_file_attr_get(self.as_ptr()).as_ref() };
        attr.map(|attr| Attribute { attr, file: self }).ok_or_else(Error::last)
    }

    /// Attribute by type, and by id if given.
    pub fn attribute(&self, attr_type: AttrType, id: Option<u16>) -> Result<Attribute<'_>> {
        error::reset();
        // SAFETY: attributes live as long as the file
        let attr = unsafe {
            sys::tsk_fs_file_attr_get_type(self.as_ptr(), attr_type.0, id.unwrap_or(0), id.is_some() as u8).as_ref()
        };
        attr.map(|attr| Attribute { attr, file: self }).ok_or_else(Error::last)
    }

    /// Calls `f` for each data unit of the default attribute in file order.
    pub fn walk<F: FnMut(&FileBlock<'_>) -> Walk>(&self, flags: FileWalkFlags, f: F) -> Result<()> {
        let mut cb = Callback::new(f);
        error::reset();
        // SAFETY: the callback state outlives the call
        let ret = unsafe { sys::tsk_fs_file_walk(self.as_ptr(), flags.0, Some(file_walk_cb::<F>), cb.as_ptr()) };
        cb.finish(ret)
    }

    /// Like [`Self::walk`] for the attribute with the given type and id.
    pub fn walk_attr<F: FnMut(&FileBlock<'_>) -> Walk>(&self, attr_type: AttrType, id: u16, flags: FileWalkFlags, f: F) -> Result<()> {
        let mut cb = Callback::new(f);
        error::reset();
        // SAFETY: the callback state outlives the call
        let ret = unsafe {
            sys::tsk_fs_file_walk_type(self.as_ptr(), attr_type.0, id, flags.0, Some(file_walk_cb::<F>), cb.as_ptr())
        };
        cb.finish(ret)
    }

    /// MD5 and SHA-1 of the file content.
    pub fn hash(&self) -> Result<([u8; 16], [u8; 20])> {
        let mut results = sys::TSK_FS_HASH_RESULTS::default();
        error::reset();
        // SAFETY: valid out pointer
        let ret = unsafe {
            sys::tsk_fs_file_hash_calc(self.as_ptr(), &mut results, sys::TSK_BASE_HASH_MD5 | sys::TSK_BASE_HASH_SHA1)
        };
        error::check_u8(ret)?;
        Ok((results.md5_digest, results.sha1_digest))
    }

    /// Owner SID ("S-1-5-21-..."), for NTFS files with security information.
    pub fn owner_sid(&self) -> Option<String> {
        let mut sid: *mut c_char = std::ptr::null_mut();
        error::reset();
        // SAFETY: on success TSK allocates the string with malloc
        let ret = unsafe { sys::tsk_fs_file_get_owner_sid(self.as_ptr(), &mut sid) };
        if ret != 0 || sid.is_null() {
            error::reset();
            return None;
        }
        let result = unsafe { crate::util::c_str(sid) }.into_owned();
        unsafe { crate::util::free(sid as *mut c_void) };
        Some(result)
    }
}

impl Drop for File<'_> {
    fn drop(&mut self) {
        if self.owned {
            // SAFETY: open and owned by self
            unsafe { sys::tsk_fs_file_close(self.as_ptr()) };
        }
    }
}

impl std::fmt::Debug for File<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("File").field("name", &self.name()).field("meta", &self.meta()).finish()
    }
}

unsafe extern "C" fn file_walk_cb<F: FnMut(&FileBlock<'_>) -> Walk>(
    _file: *mut sys::TSK_FS_FILE,
    off: i64,
    addr: u64,
    buf: *mut c_char,
    len: usize,
    flags: sys::TSK_FS_BLOCK_FLAG_ENUM,
    ptr: *mut c_void,
) -> sys::TSK_WALK_RET_ENUM {
    let flags = BlockFlags(flags);
    let data = if buf.is_null() || flags.contains(BlockFlags::AONLY) {
        &[][..]
    } else {
        // SAFETY: TSK passes len valid bytes
        unsafe { std::slice::from_raw_parts(buf as *const u8, len) }
    };
    let block = FileBlock { offset: off as u64, addr, data, flags };
    // SAFETY: ptr is our Callback
    unsafe { Callback::<F>::invoke(ptr, |f| f(&block)) }
}

fn read_result(ret: isize) -> Result<usize> {
    if ret >= 0 {
        return Ok(ret as usize);
    }
    // Reading at/after the end is reported as an error by TSK
    // SAFETY: only reads this thread's error state
    if unsafe { sys::tsk_error_get_errno() } == sys::TSK_ERR_FS_READ_OFF {
        error::reset();
        return Ok(0);
    }
    Err(Error::last())
}

/// Metadata of a file (inode, MFT entry, FAT directory entry, ...).
#[derive(Clone, Copy)]
pub struct Meta<'f> {
    meta: &'f sys::TSK_FS_META,
    fs_type: FsType,
}

impl<'f> Meta<'f> {
    pub fn as_ptr(&self) -> *const sys::TSK_FS_META {
        self.meta
    }

    /// Metadata address (inode number, MFT entry number, ...).
    pub fn addr(&self) -> u64 {
        self.meta.addr
    }

    pub fn flags(&self) -> MetaFlags {
        MetaFlags(self.meta.flags)
    }

    pub fn is_allocated(&self) -> bool {
        self.flags().contains(MetaFlags::ALLOC)
    }

    pub fn meta_type(&self) -> MetaType {
        MetaType(self.meta.type_)
    }

    pub fn is_dir(&self) -> bool {
        matches!(self.meta_type(), MetaType::DIR | MetaType::VIRT_DIR)
    }

    /// Unix permission bits (`TSK_FS_META_MODE_ENUM`).
    pub fn mode(&self) -> u32 {
        self.meta.mode as u32
    }

    pub fn link_count(&self) -> i32 {
        self.meta.nlink
    }

    pub fn size(&self) -> u64 {
        self.meta.size.max(0) as u64
    }

    pub fn uid(&self) -> u32 {
        self.meta.uid
    }

    pub fn gid(&self) -> u32 {
        self.meta.gid
    }

    /// Sequence number (NTFS), see [`super::FsFlags::HAVE_SEQ`].
    pub fn seq(&self) -> u32 {
        self.meta.seq
    }

    /// Content modified (M).
    pub fn modified(&self) -> Timestamp {
        Timestamp::new(self.meta.mtime, self.meta.mtime_nano)
    }

    /// Content accessed (A).
    pub fn accessed(&self) -> Timestamp {
        Timestamp::new(self.meta.atime, self.meta.atime_nano)
    }

    /// Metadata changed (C); NTFS: MFT entry modified.
    pub fn changed(&self) -> Timestamp {
        Timestamp::new(self.meta.ctime, self.meta.ctime_nano)
    }

    /// Created (B).
    pub fn created(&self) -> Timestamp {
        Timestamp::new(self.meta.crtime, self.meta.crtime_nano)
    }

    /// Deletion time (ext2/3/4).
    pub fn deleted(&self) -> Option<Timestamp> {
        // SAFETY: the ext2 member is the one in use for ext file systems
        self.fs_type.is_ext().then(|| unsafe {
            let ext2 = self.meta.time2.ext2;
            Timestamp::new(ext2.dtime, ext2.dtime_nano)
        })
    }

    /// Backup time (HFS+).
    pub fn backup(&self) -> Option<Timestamp> {
        // SAFETY: the hfs member is the one in use for HFS
        self.fs_type.is_hfs().then(|| unsafe {
            let hfs = self.meta.time2.hfs;
            Timestamp::new(hfs.bkup_time, hfs.bkup_time_nano)
        })
    }

    /// $FILE_NAME times (NTFS).
    pub fn ntfs_file_name_times(&self) -> Option<NtfsFileNameTimes> {
        if !self.fs_type.is_ntfs() {
            return None;
        }
        // SAFETY: the ntfs member is the one in use for NTFS
        let ntfs = unsafe { self.meta.time2.ntfs };
        Some(NtfsFileNameTimes {
            created: Timestamp::new(ntfs.fn_crtime, ntfs.fn_crtime_nano),
            modified: Timestamp::new(ntfs.fn_mtime, ntfs.fn_mtime_nano),
            accessed: Timestamp::new(ntfs.fn_atime, ntfs.fn_atime_nano),
            changed: Timestamp::new(ntfs.fn_ctime, ntfs.fn_ctime_nano),
            attr_id: ntfs.fn_id,
        })
    }

    /// Target of a symbolic link.
    pub fn link_target(&self) -> Option<Cow<'f, str>> {
        // SAFETY: NUL-terminated string owned by the metadata
        (!self.meta.link.is_null()).then(|| unsafe { crate::util::c_str(self.meta.link) })
    }

    /// The names stored in the metadata entry itself with their parent
    /// directory (NTFS $FILE_NAME attributes); also available for deleted
    /// entries without a directory entry.
    pub fn names(&self) -> Vec<MetaName> {
        let mut names = Vec::new();
        let mut ptr = self.meta.name2;
        // SAFETY: linked list owned by the metadata
        while let Some(entry) = unsafe { ptr.as_ref() } {
            let name = unsafe { crate::util::c_str(entry.name.as_ptr()) }.into_owned();
            if !name.is_empty() {
                names.push(MetaName { name, parent_addr: entry.par_inode, parent_seq: entry.par_seq });
            }
            ptr = entry.next;
        }
        names
    }

    /// `ls -l` style mode string, e.g. "r/rrwxrwxrwx".
    pub fn mode_string(&self) -> String {
        let mut buf = [0 as c_char; 32];
        // SAFETY: buf is large enough (TSK needs 12 bytes)
        unsafe {
            if sys::tsk_fs_meta_make_ls(self.meta, buf.as_mut_ptr(), buf.len()) != 0 {
                error::reset();
                return String::new();
            }
            crate::util::c_str(buf.as_ptr()).into_owned()
        }
    }
}

impl std::fmt::Debug for Meta<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Meta")
            .field("addr", &self.addr())
            .field("type", &self.meta_type())
            .field("flags", &self.flags())
            .field("size", &self.size())
            .finish()
    }
}

/// A name stored in a metadata entry, see [`Meta::names`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MetaName {
    pub name: String,
    pub parent_addr: u64,
    pub parent_seq: u32,
}

/// A directory entry.
#[derive(Clone, Copy)]
pub struct Name<'f> {
    name: &'f sys::TSK_FS_NAME,
}

impl<'f> Name<'f> {
    /// # Safety
    /// `name` must stay valid for `'f`.
    pub(crate) unsafe fn from_raw(name: &'f sys::TSK_FS_NAME) -> Self {
        Name { name }
    }

    pub fn as_ptr(&self) -> *const sys::TSK_FS_NAME {
        self.name
    }

    /// The name (UTF-8, invalid sequences replaced).
    pub fn name(&self) -> Cow<'f, str> {
        String::from_utf8_lossy(self.name_bytes())
    }

    /// The name as stored by TSK (UTF-8 converted from the on-disk encoding).
    pub fn name_bytes(&self) -> &'f [u8] {
        // SAFETY: NUL-terminated string owned by the name
        unsafe { c_bytes(self.name.name) }
    }

    /// 8.3 short name (FAT, NTFS).
    pub fn short_name(&self) -> Option<Cow<'f, str>> {
        // SAFETY: NUL-terminated string owned by the name
        let bytes = unsafe { c_bytes(self.name.shrt_name) };
        (!bytes.is_empty()).then(|| String::from_utf8_lossy(bytes))
    }

    /// Address of the metadata entry the name points to.
    pub fn meta_addr(&self) -> u64 {
        self.name.meta_addr
    }

    pub fn meta_seq(&self) -> u32 {
        self.name.meta_seq
    }

    /// Address of the parent directory.
    pub fn parent_addr(&self) -> u64 {
        self.name.par_addr
    }

    pub fn parent_seq(&self) -> u32 {
        self.name.par_seq
    }

    /// Time the file was added to the directory (APFS).
    pub fn date_added(&self) -> u64 {
        self.name.date_added
    }

    pub fn name_type(&self) -> NameType {
        NameType(self.name.type_)
    }

    pub fn flags(&self) -> NameFlags {
        NameFlags(self.name.flags)
    }

    pub fn is_allocated(&self) -> bool {
        self.flags().contains(NameFlags::ALLOC)
    }

    /// True for "." and "..".
    pub fn is_dot(&self) -> bool {
        matches!(self.name_bytes(), b"." | b"..")
    }
}

impl std::fmt::Debug for Name<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Name")
            .field("name", &self.name())
            .field("meta_addr", &self.meta_addr())
            .field("type", &self.name_type())
            .field("flags", &self.flags())
            .finish()
    }
}

/// An attribute of a file (data stream, NTFS attribute, ...).
#[derive(Clone, Copy)]
pub struct Attribute<'f> {
    attr: &'f sys::TSK_FS_ATTR,
    file: &'f File<'f>,
}

impl<'f> Attribute<'f> {
    pub fn as_ptr(&self) -> *const sys::TSK_FS_ATTR {
        self.attr
    }

    pub fn attr_type(&self) -> AttrType {
        AttrType(self.attr.type_)
    }

    pub fn id(&self) -> u16 {
        self.attr.id
    }

    /// Name, e.g. of an NTFS alternate data stream ("$Data" etc. for
    /// unnamed NTFS attributes).
    pub fn name(&self) -> Option<Cow<'f, str>> {
        // SAFETY: NUL-terminated string owned by the attribute
        let bytes = unsafe { c_bytes(self.attr.name) };
        (!bytes.is_empty()).then(|| String::from_utf8_lossy(bytes))
    }

    pub fn flags(&self) -> AttrFlags {
        AttrFlags(self.attr.flags)
    }

    pub fn is_resident(&self) -> bool {
        self.flags().contains(AttrFlags::RES)
    }

    /// Size of the content in bytes.
    pub fn size(&self) -> u64 {
        self.attr.size.max(0) as u64
    }

    /// Allocated size (non-resident attributes); the bytes between
    /// [`Self::size`] and this are slack.
    pub fn alloc_size(&self) -> u64 {
        if self.is_resident() { self.size() } else { self.attr.nrd.allocsize.max(0) as u64 }
    }

    /// Initialized size (NTFS); data after it reads as zeros.
    pub fn init_size(&self) -> u64 {
        if self.is_resident() { self.size() } else { self.attr.nrd.initsize.max(0) as u64 }
    }

    /// Compression unit size in data units (NTFS), 0 if not compressed.
    pub fn compression_unit_size(&self) -> u32 {
        if self.is_resident() { 0 } else { self.attr.nrd.compsize }
    }

    /// Data runs of a non-resident attribute.
    pub fn runs(&self) -> Vec<Run> {
        if self.is_resident() {
            return Vec::new();
        }
        // SAFETY: run list owned by the attribute
        unsafe { Run::collect(self.attr.nrd.run) }
    }

    /// Content of a resident attribute.
    pub fn resident_data(&self) -> Option<&'f [u8]> {
        if !self.is_resident() || self.attr.rd.buf.is_null() {
            return None;
        }
        let len = self.attr.rd.buf_size.min(self.size() as usize);
        // SAFETY: buffer of buf_size bytes owned by the attribute
        Some(unsafe { std::slice::from_raw_parts(self.attr.rd.buf, len) })
    }

    /// Reads the attribute content; with [`ReadFlags::SLACK`] up to the
    /// allocated size.
    pub fn read_at(&self, offset: u64, buf: &mut [u8], flags: ReadFlags) -> Result<usize> {
        let end = if flags.contains(ReadFlags::SLACK) { self.alloc_size() } else { self.size() };
        if buf.is_empty() || offset >= end {
            return Ok(0);
        }
        error::reset();
        // SAFETY: buf is valid for buf.len() bytes
        let ret = unsafe {
            sys::tsk_fs_attr_read(self.attr, offset as i64, buf.as_mut_ptr() as *mut c_char, buf.len(), flags.0)
        };
        read_result(ret)
    }

    /// `Read + Seek` over the attribute content.
    pub fn reader(&self) -> FileReader<'f> {
        FileReader {
            file: self.file,
            attr: Some((self.attr_type(), self.id())),
            pos: 0,
            size: self.size(),
            flags: ReadFlags::empty(),
        }
    }

    /// Calls `f` for each data unit of the attribute.
    pub fn walk<F: FnMut(&FileBlock<'_>) -> Walk>(&self, flags: FileWalkFlags, f: F) -> Result<()> {
        let mut cb = Callback::new(f);
        error::reset();
        // SAFETY: the callback state outlives the call
        let ret = unsafe { sys::tsk_fs_attr_walk(self.attr, flags.0, Some(file_walk_cb::<F>), cb.as_ptr()) };
        cb.finish(ret)
    }
}

impl std::fmt::Debug for Attribute<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Attribute")
            .field("type", &self.attr_type())
            .field("id", &self.id())
            .field("name", &self.name())
            .field("flags", &self.flags())
            .field("size", &self.size())
            .finish()
    }
}

/// `Read + Seek` over a file's content or one of its attributes.
pub struct FileReader<'f> {
    file: &'f File<'f>,
    attr: Option<(AttrType, u16)>,
    pos: u64,
    size: u64,
    flags: ReadFlags,
}

impl FileReader<'_> {
    /// Also reads the slack space after the end of the content.
    pub fn with_slack(mut self) -> Self {
        self.flags |= ReadFlags::SLACK;
        let alloc = match self.attr {
            Some((t, id)) => self.file.attribute(t, Some(id)).map(|a| a.alloc_size()),
            None => self.file.default_attribute().map(|a| a.alloc_size()),
        };
        self.size = self.size.max(alloc.unwrap_or(0));
        self
    }

    pub fn len(&self) -> u64 {
        self.size
    }

    pub fn is_empty(&self) -> bool {
        self.size == 0
    }
}

impl Read for FileReader<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.pos >= self.size {
            return Ok(0);
        }
        let len = buf.len().min((self.size - self.pos) as usize);
        let buf = &mut buf[..len];
        let n = match self.attr {
            Some((t, id)) => self.file.read_attr_at(t, id, self.pos, buf, self.flags)?,
            None => self.file.read_at(self.pos, buf, self.flags)?,
        };
        self.pos += n as u64;
        Ok(n)
    }
}

impl Seek for FileReader<'_> {
    fn seek(&mut self, pos: SeekFrom) -> io::Result<u64> {
        let new = match pos {
            SeekFrom::Start(p) => Some(p),
            SeekFrom::End(d) => self.size.checked_add_signed(d),
            SeekFrom::Current(d) => self.pos.checked_add_signed(d),
        };
        self.pos = new.ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "seek before start"))?;
        Ok(self.pos)
    }
}
