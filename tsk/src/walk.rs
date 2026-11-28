//! Discovery of the file systems in an image (replacement for the C++
//! `TskAuto` class).

use crate::error::{Error, Result};
use crate::fs::{FileSystem, FsType};
use crate::img::Image;
use crate::pool::{Pool, PoolType, PoolVolume};
use crate::vs::{PartitionFlags, VolumeSystem};

/// Where a file system was found.
#[derive(Debug, Clone)]
pub enum FsLocation {
    /// At a byte offset of the image, outside of a volume system
    Image { offset: u64 },
    /// In a partition (index into the partition list)
    Partition { addr: u32, offset: u64, description: String },
    /// In a volume of a pool (APFS container) at the given image offset
    PoolVolume { pool_offset: u64, partition: Option<u32>, volume: PoolVolume },
}

/// Opens every file system in `image` and passes it to `f`: the volume
/// system's partitions, pools inside partitions or the whole image, and a
/// file system at offset 0 if there is no volume system.
///
/// Encrypted pool volumes are skipped unless `password` unlocks them.
/// Partitions without a recognizable file system are skipped. `f` gets the
/// result of each open attempt that found a known structure.
pub fn discover(
    image: &Image,
    password: Option<&str>,
    mut f: impl FnMut(&FsLocation, Result<&FileSystem<'_>>),
) -> Result<()> {
    match VolumeSystem::open(image, 0) {
        Ok(vs) => {
            for part in vs.partitions().filter(|p| p.flags().contains(PartitionFlags::ALLOC)) {
                let location =
                    FsLocation::Partition { addr: part.addr(), offset: part.byte_offset(), description: part.description() };
                match FileSystem::open_partition_with(part, FsType::DETECT, password) {
                    Ok(fs) => f(&location, Ok(&fs)),
                    Err(fs_error) => {
                        if let Ok(pool) = part.open_pool() {
                            visit_pool(&pool, Some(part.addr()), password, &mut f);
                        } else if !is_unknown_type(&fs_error) {
                            f(&location, Err(fs_error));
                        }
                    }
                }
            }
            Ok(())
        }
        Err(_) => {
            let location = FsLocation::Image { offset: 0 };
            match FileSystem::open_with(image, 0, FsType::DETECT, password) {
                Ok(fs) => {
                    f(&location, Ok(&fs));
                    Ok(())
                }
                Err(fs_error) => match Pool::open(image, 0, PoolType::DETECT) {
                    Ok(pool) => {
                        visit_pool(&pool, None, password, &mut f);
                        Ok(())
                    }
                    Err(_) => Err(fs_error),
                },
            }
        }
    }
}

fn visit_pool(
    pool: &Pool<'_>,
    partition: Option<u32>,
    password: Option<&str>,
    f: &mut impl FnMut(&FsLocation, Result<&FileSystem<'_>>),
) {
    for volume in pool.volumes() {
        if volume.is_encrypted() && password.is_none() {
            continue;
        }
        let location = FsLocation::PoolVolume { pool_offset: pool.img_offset(), partition, volume: volume.clone() };
        match pool.open_fs(&volume, FsType::DETECT, password) {
            Ok(fs) => f(&location, Ok(&fs)),
            Err(e) => f(&location, Err(e)),
        }
    }
}

fn is_unknown_type(error: &Error) -> bool {
    error.code() == tsk_sys::TSK_ERR_FS_UNKTYPE
}
