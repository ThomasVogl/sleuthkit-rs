//! Volume systems (partition tables).

use std::ffi::c_char;
use std::marker::PhantomData;
use std::ptr::NonNull;

use tsk_sys as sys;

use crate::error::{self, Result};
use crate::fs::{FileSystem, FsType};
use crate::img::Image;
use crate::pool::{Pool, PoolType};
use crate::util::{c_str, flags, type_id};

type_id! {
    /// Volume system type (`TSK_VS_TYPE_ENUM`).
    VsType: sys::TSK_VS_TYPE_ENUM {
        DETECT = sys::TSK_VS_TYPE_DETECT;
        DOS = sys::TSK_VS_TYPE_DOS;
        BSD = sys::TSK_VS_TYPE_BSD;
        SUN = sys::TSK_VS_TYPE_SUN;
        MAC = sys::TSK_VS_TYPE_MAC;
        GPT = sys::TSK_VS_TYPE_GPT;
        APFS = sys::TSK_VS_TYPE_APFS;
        UNSUPPORTED = sys::TSK_VS_TYPE_UNSUPP;
    }
}

impl VsType {
    pub fn name(self) -> String {
        // SAFETY: returns a static string or NULL
        unsafe { c_str(sys::tsk_vs_type_toname(self.0)) }.into_owned()
    }

    pub fn description(self) -> String {
        // SAFETY: returns a static string or NULL
        unsafe { c_str(sys::tsk_vs_type_todesc(self.0)) }.into_owned()
    }

    /// Parses a name as accepted by the TSK tools (`-t`), e.g. "gpt".
    pub fn from_name(name: &str) -> Option<Self> {
        let name = crate::util::c_string(name).ok()?;
        // SAFETY: valid C string
        let id = unsafe { sys::tsk_vs_type_toid_utf8(name.as_ptr()) };
        (id != sys::TSK_VS_TYPE_UNSUPP).then_some(Self(id))
    }
}

impl std::fmt::Debug for VsType {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "VsType({})", self.name())
    }
}

flags! {
    /// Partition flags (`TSK_VS_PART_FLAG_ENUM`).
    PartitionFlags: sys::TSK_VS_PART_FLAG_ENUM {
        /// A partition in the table
        ALLOC = sys::TSK_VS_PART_FLAG_ALLOC;
        /// Space not covered by a partition
        UNALLOC = sys::TSK_VS_PART_FLAG_UNALLOC;
        /// Partition table / volume system metadata
        META = sys::TSK_VS_PART_FLAG_META;
        ALL = sys::TSK_VS_PART_FLAG_ALL;
    }
}

/// An open volume system of an [`Image`].
pub struct VolumeSystem<'img> {
    ptr: NonNull<sys::TSK_VS_INFO>,
    _img: PhantomData<&'img Image>,
}

// SAFETY: the partition list is not modified after opening; reads go through
// the image, which is thread-safe
unsafe impl Send for VolumeSystem<'_> {}
unsafe impl Sync for VolumeSystem<'_> {}

impl<'img> VolumeSystem<'img> {
    /// Opens the volume system at a byte offset, detecting its type.
    pub fn open(image: &'img Image, offset: u64) -> Result<Self> {
        Self::open_with(image, offset, VsType::DETECT)
    }

    pub fn open_with(image: &'img Image, offset: u64, vs_type: VsType) -> Result<Self> {
        error::reset();
        // SAFETY: the image is open and outlives the volume system
        let ptr = unsafe { sys::tsk_vs_open(image.as_ptr(), offset, vs_type.0) };
        Ok(VolumeSystem { ptr: error::check_ptr(ptr)?, _img: PhantomData })
    }

    pub fn as_ptr(&self) -> *mut sys::TSK_VS_INFO {
        self.ptr.as_ptr()
    }

    fn info(&self) -> &sys::TSK_VS_INFO {
        // SAFETY: valid while self is alive
        unsafe { self.ptr.as_ref() }
    }

    pub fn vs_type(&self) -> VsType {
        VsType(self.info().vstype)
    }

    /// Byte offset of the volume system in the image.
    pub fn offset(&self) -> u64 {
        self.info().offset
    }

    /// Size of the sectors partition addresses are given in.
    pub fn block_size(&self) -> u32 {
        self.info().block_size
    }

    /// True if the volume system was read from a backup (e.g. backup GPT).
    pub fn is_backup(&self) -> bool {
        self.info().is_backup != 0
    }

    pub fn is_big_endian(&self) -> bool {
        self.info().endian == sys::TSK_BIG_ENDIAN
    }

    pub fn partition_count(&self) -> u32 {
        self.info().part_count
    }

    /// Partition by index (`addr`), including unallocated and meta entries.
    pub fn partition(&self, index: u32) -> Option<Partition<'_>> {
        // SAFETY: returns NULL for an invalid index
        let ptr = unsafe { sys::tsk_vs_part_get(self.as_ptr(), index) };
        // SAFETY: entries of the partition list live as long as the volume system
        NonNull::new(ptr as *mut _).map(|ptr| Partition { part: unsafe { ptr.as_ref() }, vs: self })
    }

    /// All entries of the partition list, sorted by start sector; contains
    /// the partitions, the space between them and the partition tables.
    pub fn partitions(&self) -> impl Iterator<Item = Partition<'_>> {
        (0..self.partition_count()).filter_map(|i| self.partition(i))
    }

    /// Reads sectors (in [`Self::block_size`] units) relative to the start of
    /// the volume system.
    pub fn read_block(&self, addr: u64, buf: &mut [u8]) -> Result<usize> {
        error::reset();
        // SAFETY: buf is valid for buf.len() bytes
        let ret = unsafe { sys::tsk_vs_read_block(self.as_ptr(), addr, buf.as_mut_ptr() as *mut c_char, buf.len()) };
        error::check_len(ret)
    }
}

impl Drop for VolumeSystem<'_> {
    fn drop(&mut self) {
        // SAFETY: open and owned by self
        unsafe { sys::tsk_vs_close(self.as_ptr()) };
    }
}

impl std::fmt::Debug for VolumeSystem<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VolumeSystem")
            .field("type", &self.vs_type())
            .field("offset", &self.offset())
            .field("block_size", &self.block_size())
            .field("partitions", &self.partition_count())
            .finish()
    }
}

/// An entry of a volume system's partition list.
#[derive(Clone, Copy)]
pub struct Partition<'vs> {
    part: &'vs sys::TSK_VS_PART_INFO,
    vs: &'vs VolumeSystem<'vs>,
}

impl<'vs> Partition<'vs> {
    pub fn as_ptr(&self) -> *const sys::TSK_VS_PART_INFO {
        self.part
    }

    pub fn volume_system(&self) -> &'vs VolumeSystem<'vs> {
        self.vs
    }

    /// Index in the partition list.
    pub fn addr(&self) -> u32 {
        self.part.addr
    }

    /// First sector, relative to the volume system.
    pub fn start(&self) -> u64 {
        self.part.start
    }

    /// Length in sectors.
    pub fn len(&self) -> u64 {
        self.part.len
    }

    pub fn is_empty(&self) -> bool {
        self.part.len == 0
    }

    /// Byte offset of the partition in the image.
    pub fn byte_offset(&self) -> u64 {
        self.vs.offset() + self.part.start * u64::from(self.vs.block_size())
    }

    pub fn byte_len(&self) -> u64 {
        self.part.len * u64::from(self.vs.block_size())
    }

    /// Description, e.g. "NTFS / exFAT (0x07)" or "Unallocated".
    pub fn description(&self) -> String {
        // SAFETY: NUL-terminated string owned by the partition
        unsafe { c_str(self.part.desc) }.into_owned()
    }

    /// Partition table the entry is in (-1 for unallocated space / meta).
    pub fn table_num(&self) -> i8 {
        self.part.table_num
    }

    /// Slot in the partition table (-1 for unallocated space / meta).
    pub fn slot_num(&self) -> i8 {
        self.part.slot_num
    }

    pub fn flags(&self) -> PartitionFlags {
        PartitionFlags(self.part.flags)
    }

    pub fn is_allocated(&self) -> bool {
        self.flags().contains(PartitionFlags::ALLOC)
    }

    /// Reads at a byte offset relative to the start of the partition.
    pub fn read_at(&self, offset: u64, buf: &mut [u8]) -> Result<usize> {
        error::reset();
        // SAFETY: buf is valid for buf.len() bytes
        let ret = unsafe { sys::tsk_vs_part_read(self.part, offset as i64, buf.as_mut_ptr() as *mut c_char, buf.len()) };
        error::check_len(ret)
    }

    /// Reads sectors relative to the start of the partition.
    pub fn read_block(&self, addr: u64, buf: &mut [u8]) -> Result<usize> {
        error::reset();
        // SAFETY: buf is valid for buf.len() bytes
        let ret = unsafe { sys::tsk_vs_part_read_block(self.part, addr, buf.as_mut_ptr() as *mut c_char, buf.len()) };
        error::check_len(ret)
    }

    /// Opens the file system in the partition, detecting its type.
    pub fn open_fs(&self) -> Result<FileSystem<'vs>> {
        FileSystem::open_partition(*self, FsType::DETECT, None)
    }

    /// Opens a pool (APFS container, LVM) in the partition.
    pub fn open_pool(&self) -> Result<Pool<'vs>> {
        Pool::open_partition(*self, PoolType::DETECT)
    }
}

impl std::fmt::Debug for Partition<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Partition")
            .field("addr", &self.addr())
            .field("start", &self.start())
            .field("len", &self.len())
            .field("description", &self.description())
            .field("flags", &self.flags())
            .finish()
    }
}
