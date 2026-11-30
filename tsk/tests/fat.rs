//! Tests against FAT images created at test time with the fatfs crate.

use std::io::{Cursor, Read, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::Arc;

use tsk::{
    BlockFlags, BlockWalkFlags, DirWalkFlags, ErrorKind, FileSystem, FsType, HashDb, Image, MetaFlags, PartitionFlags,
    ReadFlags, SharedFileSystem, VolumeSystem, VsType, Walk,
};

const SECTOR: u64 = 512;
const PART_START: u64 = 2048;

const HELLO: &[u8] = b"Hello, Sleuth Kit!\n";

fn big_content() -> Vec<u8> {
    (0..100_000u32).flat_map(|i| i.to_le_bytes()).collect()
}

/// A 16 MiB FAT16 volume with /hello.txt, /dir/big.bin and the deleted
/// /deleted.txt.
fn fat_volume() -> Vec<u8> {
    let mut data = Cursor::new(vec![0u8; 16 << 20]);
    fatfs::format_volume(&mut data, fatfs::FormatVolumeOptions::new().volume_label(*b"TSKTEST    ")).unwrap();
    {
        let fs = fatfs::FileSystem::new(&mut data, fatfs::FsOptions::new()).unwrap();
        let root = fs.root_dir();
        root.create_file("hello.txt").unwrap().write_all(HELLO).unwrap();
        root.create_dir("dir").unwrap().create_file("big.bin").unwrap().write_all(&big_content()).unwrap();
        root.create_file("deleted.txt").unwrap().write_all(b"deleted content").unwrap();
        root.remove("deleted.txt").unwrap();
        drop(root);
        fs.unmount().unwrap();
    }
    data.into_inner()
}

/// The FAT volume behind an MBR with one partition at sector 2048.
fn mbr_disk() -> Vec<u8> {
    let volume = fat_volume();
    let mut disk = vec![0u8; (PART_START * SECTOR) as usize];
    let entry = &mut disk[446..462];
    entry[4] = 0x06; // FAT16
    entry[8..12].copy_from_slice(&(PART_START as u32).to_le_bytes());
    entry[12..16].copy_from_slice(&((volume.len() as u64 / SECTOR) as u32).to_le_bytes());
    disk[510] = 0x55;
    disk[511] = 0xaa;
    disk.extend_from_slice(&volume);
    disk
}

fn write_temp(dir: &Path, name: &str, data: &[u8]) -> std::path::PathBuf {
    let path = dir.join(name);
    std::fs::write(&path, data).unwrap();
    path
}

/// Writes the test images to $TSK_TEST_OUT, e.g. to compare the examples with
/// the native TSK tools: `cargo test --test fat dump -- --ignored`
#[test]
#[ignore]
fn dump_test_images() {
    let dir = std::env::var_os("TSK_TEST_OUT").expect("set TSK_TEST_OUT");
    write_temp(Path::new(&dir), "fat16.raw", &fat_volume());
    write_temp(Path::new(&dir), "mbr-fat16.raw", &mbr_disk());
}

#[test]
fn version() {
    assert_eq!(tsk::version(), "4.15.0");
}

#[test]
fn open_missing_image() {
    let error = Image::open("does-not-exist.raw").unwrap_err();
    assert_eq!(error.kind(), ErrorKind::Image);
    assert!(!error.message().is_empty());
}

#[test]
fn raw_image_and_file_system() {
    let tmp = tempfile::tempdir().unwrap();
    let path = write_temp(tmp.path(), "fat.raw", &fat_volume());
    let image = Image::open(&path).unwrap();
    assert_eq!(image.size(), 16 << 20);
    assert_eq!(image.sector_size(), 512);
    assert_eq!(image.image_type(), tsk::ImageType::RAW);
    assert_eq!(image.segments(), vec![path.clone()]);

    let mut boot = [0u8; 512];
    image.read_exact_at(0, &mut boot).unwrap();
    assert_eq!(&boot[510..], &[0x55, 0xaa]);

    let fs = FileSystem::open(&image, 0).unwrap();
    assert!(fs.fs_type().is_fat(), "{:?}", fs.fs_type());
    assert_eq!(fs.fs_type(), FsType::FAT16);
    let fsstat = fs.fsstat_report().unwrap();
    assert!(fsstat.contains("TSKTEST"), "{fsstat}");

    let hello = fs.open_file("/hello.txt").unwrap();
    assert_eq!(hello.size(), HELLO.len() as u64);
    assert_eq!(hello.read_to_vec().unwrap(), HELLO);
    let meta = hello.meta().unwrap();
    assert!(meta.is_allocated());
    assert!(meta.modified().is_set());
    assert_eq!(fs.path_to_inode("/hello.txt").unwrap(), Some(meta.addr()));
    assert_eq!(fs.path_to_inode("/nope.txt").unwrap(), None);
    assert_eq!(fs.find_names(meta.addr()).unwrap(), vec!["/hello.txt".to_string()]);

    // Slack: the cluster holds more than the file
    let mut slack = vec![0u8; 4096];
    let n = hello.read_at(0, &mut slack, ReadFlags::SLACK).unwrap();
    assert!(n > HELLO.len());

    // Read + Seek and the hash
    let big = fs.open_file("/dir/big.bin").unwrap();
    let expected = big_content();
    let mut reader = big.reader();
    reader.seek(SeekFrom::Start(1000)).unwrap();
    let mut buf = [0u8; 16];
    reader.read_exact(&mut buf).unwrap();
    assert_eq!(&buf, &expected[1000..1016]);
    assert_eq!(big.read_to_vec().unwrap(), expected);
    let (md5, _sha1) = big.hash().unwrap();
    assert_ne!(md5, [0; 16]);

    // Block map of the file and block owners
    let mut blocks = Vec::new();
    big.walk(tsk::FileWalkFlags::AONLY, |b| {
        blocks.push(b.addr);
        Walk::Continue
    })
    .unwrap();
    assert!(!blocks.is_empty());
    let attr = big.default_attribute().unwrap();
    assert_eq!(attr.size(), expected.len() as u64);
    assert!(attr.runs().iter().any(|r| r.contains(blocks[0])));
    let owners = fs.find_block_owners(blocks[0]).unwrap();
    assert!(owners.iter().any(|(inode, _, _)| *inode == big.meta().unwrap().addr()), "{owners:?}");
    assert!(fs.block_flags(blocks[0]).unwrap().contains(BlockFlags::ALLOC));

    let istat = fs.istat_report(big.meta().unwrap().addr(), 0, 0, false).unwrap();
    assert!(istat.contains("big.bin") || istat.contains("BIG.BIN"), "{istat}");
}

#[test]
fn directories_and_deleted_files() {
    let tmp = tempfile::tempdir().unwrap();
    let image = Image::open(write_temp(tmp.path(), "fat.raw", &fat_volume())).unwrap();
    let fs = FileSystem::open(&image, 0).unwrap();

    let root = fs.root_dir().unwrap();
    let names: Vec<String> = root.names().map(|n| n.name().into_owned()).collect();
    assert!(names.contains(&"hello.txt".to_string()), "{names:?}");
    assert!(names.contains(&"dir".to_string()), "{names:?}");

    let mut all = Vec::new();
    fs.dir_walk(fs.root_inode(), DirWalkFlags::ALLOC | DirWalkFlags::UNALLOC | DirWalkFlags::RECURSE, |file, path| {
        let name = file.name().unwrap();
        all.push((format!("{path}{}", name.name()), name.is_allocated()));
        Walk::Continue
    })
    .unwrap();
    assert!(all.contains(&("dir/big.bin".to_string(), true)), "{all:?}");

    // FAT keeps the deleted entry with its first character overwritten
    let (deleted_name, _) = all.iter().find(|(n, alloc)| !alloc && n.ends_with("eleted.txt")).expect("deleted entry");
    let dir_entry = root.entries().find(|f| f.name().unwrap().name().ends_with("eleted.txt")).unwrap();
    assert!(!dir_entry.name().unwrap().is_allocated(), "{deleted_name}");
    // Recovery of the deleted content
    assert_eq!(dir_entry.read_to_vec().unwrap(), b"deleted content");

    let mut deleted = 0;
    fs.meta_walk(fs.first_inode(), fs.last_inode(), MetaFlags::UNALLOC | MetaFlags::USED, |file| {
        if file.meta().is_some_and(|m| !m.is_allocated()) {
            deleted += 1;
        }
        Walk::Continue
    })
    .unwrap();
    assert!(deleted >= 1);

    // Unallocated space
    let mut unalloc = 0u64;
    fs.block_walk(fs.first_block(), fs.last_block(), BlockWalkFlags::UNALLOC | BlockWalkFlags::AONLY, |b| {
        assert!(b.flags.contains(BlockFlags::UNALLOC));
        unalloc += 1;
        Walk::Continue
    })
    .unwrap();
    assert!(unalloc > 0);
}

/// FAT times as written by a clock that always tells the same time.
#[derive(Debug)]
struct FixedClock(fatfs::DateTime);

impl fatfs::TimeProvider for FixedClock {
    fn get_current_date(&self) -> fatfs::Date {
        self.0.date
    }

    fn get_current_date_time(&self) -> fatfs::DateTime {
        self.0
    }
}

const fn clock(year: u16, month: u16, day: u16, hour: u16, min: u16, sec: u16) -> FixedClock {
    FixedClock(fatfs::DateTime {
        date: fatfs::Date { year, month, day },
        time: fatfs::Time { hour, min, sec, millis: 0 },
    })
}

static IN_2024: FixedClock = clock(2024, 5, 17, 12, 34, 56);
static IN_2040: FixedClock = clock(2040, 1, 2, 3, 4, 6);

#[test]
fn fat_times_are_the_wall_clock_counted_as_utc() {
    let mut data = Cursor::new(vec![0u8; 16 << 20]);
    fatfs::format_volume(&mut data, fatfs::FormatVolumeOptions::new()).unwrap();
    for (name, clock) in [("2024.txt", &IN_2024), ("2040.txt", &IN_2040)] {
        data.set_position(0);
        let options = fatfs::FsOptions::new().time_provider(clock);
        let fs = fatfs::FileSystem::new(&mut data, options).unwrap();
        fs.root_dir().create_file(name).unwrap().write_all(b"x").unwrap();
        fs.unmount().unwrap();
    }
    let tmp = tempfile::tempdir().unwrap();
    let image = Image::open(write_temp(tmp.path(), "fat.raw", data.get_ref())).unwrap();
    let fs = FileSystem::open(&image, 0).unwrap();

    // Not shifted by the time zone of the computer running the test, and
    // past 2038
    let meta = fs.open_file("/2024.txt").unwrap().meta().unwrap().modified();
    assert_eq!(meta.secs, 1_715_949_296, "2024-05-17 12:34:56");
    let accessed = fs.open_file("/2024.txt").unwrap().meta().unwrap().accessed();
    assert_eq!(accessed.secs, 1_715_904_000, "2024-05-17, a date only");
    let meta = fs.open_file("/2040.txt").unwrap().meta().unwrap().modified();
    assert_eq!(meta.secs, 2_209_086_246, "2040-01-02 03:04:06");
}

#[test]
fn orphan_search_uses_the_named_set_of_the_caller() {
    let tmp = tempfile::tempdir().unwrap();
    let image = Image::open(write_temp(tmp.path(), "fat.raw", &fat_volume())).unwrap();
    let orphans = |fs: &FileSystem<'_>| -> Vec<u64> {
        let dir = fs.open_dir_meta(fs.last_inode()).unwrap();
        let mut addrs: Vec<u64> = dir.names().filter(|n| !n.is_dot()).map(|n| n.meta_addr()).collect();
        addrs.sort_unstable();
        addrs
    };
    let own = orphans(&FileSystem::open(&image, 0).unwrap());

    // The set libtsk builds itself: unallocated entries named anywhere
    let fs = FileSystem::open(&image, 0).unwrap();
    let mut named = Vec::new();
    let flags = DirWalkFlags::ALLOC | DirWalkFlags::UNALLOC | DirWalkFlags::RECURSE | DirWalkFlags::NOORPHAN;
    fs.dir_walk(fs.root_inode(), flags, |file, _| {
        if let Some(meta) = file.meta()
            && meta.flags().contains(MetaFlags::UNALLOC)
        {
            named.push(meta.addr());
        }
        Walk::Continue
    })
    .unwrap();
    assert!(!named.is_empty());

    let fs = FileSystem::open(&image, 0).unwrap();
    fs.set_inum_named(&named).unwrap();
    assert_eq!(orphans(&fs), own);

    // Without names, the deleted file counts as orphan; once set, the set
    // stays
    let fs = FileSystem::open(&image, 0).unwrap();
    fs.set_inum_named(&[]).unwrap();
    fs.set_inum_named(&named).unwrap();
    let without = orphans(&fs);
    assert!(named.iter().all(|a| without.binary_search(a).is_ok()), "{named:?} {without:?}");
}

#[test]
fn walk_stops_and_propagates_panics() {
    let tmp = tempfile::tempdir().unwrap();
    let image = Image::open(write_temp(tmp.path(), "fat.raw", &fat_volume())).unwrap();
    let fs = FileSystem::open(&image, 0).unwrap();

    let mut count = 0;
    fs.dir_walk(fs.root_inode(), DirWalkFlags::ALLOC | DirWalkFlags::RECURSE, |_, _| {
        count += 1;
        Walk::Stop
    })
    .unwrap();
    assert_eq!(count, 1);

    let panic = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        let _ = fs.dir_walk(fs.root_inode(), DirWalkFlags::ALLOC, |_, _| panic!("boom"));
    }));
    assert!(panic.is_err());
    // The file system is still usable afterwards
    assert!(fs.open_file("/hello.txt").is_ok());
}

#[test]
fn volume_system() {
    let tmp = tempfile::tempdir().unwrap();
    let image = Image::open(write_temp(tmp.path(), "disk.raw", &mbr_disk())).unwrap();
    let vs = VolumeSystem::open(&image, 0).unwrap();
    assert_eq!(vs.vs_type(), VsType::DOS);
    assert_eq!(vs.block_size(), 512);

    let parts: Vec<_> = vs.partitions().filter(|p| p.flags().contains(PartitionFlags::ALLOC)).collect();
    assert_eq!(parts.len(), 1, "{:?}", vs.partitions().collect::<Vec<_>>());
    let part = parts[0];
    assert_eq!(part.start(), PART_START);
    assert_eq!(part.byte_offset(), PART_START * SECTOR);
    assert!(part.description().contains("FAT16"), "{}", part.description());

    let fs = part.open_fs().unwrap();
    assert_eq!(fs.offset(), PART_START * SECTOR);
    assert_eq!(fs.open_file("/hello.txt").unwrap().read_to_vec().unwrap(), HELLO);

    let mut found = Vec::new();
    tsk::discover(&image, None, |location, fs| {
        found.push((format!("{location:?}"), fs.map(|fs| fs.fs_type())));
    })
    .unwrap();
    assert_eq!(found.len(), 1, "{found:?}");
    assert_eq!(found[0].1.as_ref().unwrap(), &FsType::FAT16);
}

#[test]
fn image_from_rust_source() {
    let image = Image::from_reader(Cursor::new(mbr_disk()), 512).unwrap();
    assert_eq!(image.image_type(), tsk::ImageType::EXTERNAL);
    let vs = VolumeSystem::open(&image, 0).unwrap();
    let part = vs.partitions().find(|p| p.is_allocated()).unwrap();
    let fs = part.open_fs().unwrap();
    assert_eq!(fs.open_file("/dir/big.bin").unwrap().read_to_vec().unwrap(), big_content());

    // The image can be shared between threads
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                let file = fs.open_file("/dir/big.bin").unwrap();
                assert_eq!(file.read_to_vec().unwrap(), big_content());
            });
        }
    });
}

#[test]
fn image_source_errors_are_reported() {
    struct Failing;
    impl tsk::ImageSource for Failing {
        fn read_at(&mut self, _offset: u64, _buf: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("device gone"))
        }
    }
    let image = Image::from_source(Failing, 1 << 20, 512).unwrap();
    let mut buf = [0u8; 512];
    let error = image.read_at(0, &mut buf).unwrap_err();
    assert!(error.message().contains("device gone"), "{error}");
}

#[test]
fn hash_database() {
    let tmp = tempfile::tempdir().unwrap();
    let db = HashDb::create(tmp.path().join("hashes.kdb")).unwrap();
    assert!(db.accepts_updates());
    let md5 = "d41d8cd98f00b204e9800998ecf8427e";
    db.add_entry(Some("empty.txt"), Some(md5), None, None, Some("empty file")).unwrap();
    assert!(db.contains(md5).unwrap());
    assert!(!db.contains("00000000000000000000000000000000").unwrap());

    let mut raw = [0u8; 16];
    for (i, byte) in raw.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&md5[i * 2..i * 2 + 2], 16).unwrap();
    }
    assert!(db.contains_raw(&raw).unwrap());

    let mut names = Vec::new();
    assert!(db.lookup(md5, |_, name| {
        names.push(name.to_string());
        Walk::Continue
    })
    .unwrap());
}

#[test]
fn shared_file_system_outlives_borrow_of_image() {
    let tmp = tempfile::tempdir().unwrap();
    let path = write_temp(tmp.path(), "mbr.raw", &mbr_disk());
    let image = Arc::new(Image::open(&path).unwrap());

    // One file system per thread, stored without a lifetime, opened at the
    // partition's byte offset
    let handles: Vec<SharedFileSystem> = (0..4)
        .map(|_| SharedFileSystem::open(Arc::clone(&image), PART_START * SECTOR, FsType::DETECT, None).unwrap())
        .collect();
    assert_eq!(Arc::strong_count(&image), 5);
    drop(image);

    let threads: Vec<_> = handles
        .into_iter()
        .map(|fs| {
            std::thread::spawn(move || {
                assert!(fs.pool().is_none());
                assert_eq!(fs.get().offset(), PART_START * SECTOR);
                let big = fs.get().open_file("/dir/big.bin").unwrap();
                big.read_to_vec().unwrap()
            })
        })
        .collect();
    for thread in threads {
        assert_eq!(thread.join().unwrap(), big_content());
    }
}

#[test]
fn shared_file_system_reports_open_errors() {
    let tmp = tempfile::tempdir().unwrap();
    let path = write_temp(tmp.path(), "zero.raw", &vec![0u8; 1 << 20]);
    let image = Arc::new(Image::open(&path).unwrap());
    assert!(SharedFileSystem::open(Arc::clone(&image), 0, FsType::DETECT, None).is_err());
    assert_eq!(Arc::strong_count(&image), 1);
}
