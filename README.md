# sleuthkit-rs

Rust bindings to [The Sleuth Kit](https://www.sleuthkit.org/) (libtsk 4.15), linked against the
`sleuthkit-libtsk` NuGet package built from the fork
[ThomasVogl/sleuthkit](https://github.com/ThomasVogl/sleuthkit).

| Crate | Content |
|---|---|
| `tsk-sys` | Raw FFI bindings (bindgen), links `libtsk.lib` from the NuGet package |
| `tsk` | Safe wrapper: images, volume systems, pools, file systems, files, attributes, hash databases |

Platform: Windows x64 (`x86_64-pc-windows-msvc`) only, like the package.

## Building

1. Build the NuGet package in the sleuthkit fork (Visual Studio 2026, v145 toolset):

   ```powershell
   ..\sleuthkit\win32\libtsk-nuget\build-libtsk-nuget.ps1
   ```

   This writes `..\sleuthkit\win32\nuget-local\sleuthkit-libtsk.<version>.nupkg`.

2. `cargo build` / `cargo test`

The build script of `tsk-sys` takes the package with the highest version from the feed and
extracts it into `OUT_DIR`; no `nuget.exe` and no libclang are needed. Variables:

| Variable | Meaning |
|---|---|
| `TSK_NUGET_FEED` | Directory with `sleuthkit-libtsk.*.nupkg` (default `../sleuthkit/win32/nuget-local`) |
| `TSK_NUGET_PACKAGE` | Path of a specific `.nupkg` |
| `TSK_SYS_UPDATE_BINDINGS=1` | With `--features bindgen`: write the regenerated bindings to `tsk-sys/src/bindings.rs` |

libtsk is linked statically. The DLLs it was built with (`libewf`, `zlib`, `bzip2`, `libvhdi`,
`libvmdk`, `libcrypto-1_1-x64`) are copied to `target/<profile>/` (and `deps/`, `examples/`);
ship them next to your executable. Their directory is available to build scripts of dependent
crates as `DEP_TSK_BIN`.

To regenerate the bindings after updating the package (requires LLVM/libclang):

```sh
TSK_SYS_UPDATE_BINDINGS=1 cargo build -p tsk-sys --features bindgen
```

## Usage

```rust
use tsk::{DirWalkFlags, Image, VolumeSystem, Walk};

let image = Image::open(r"C:\cases\disk.E01")?;
let vs = VolumeSystem::open(&image, 0)?;
for part in vs.partitions().filter(|p| p.is_allocated()) {
    let Ok(fs) = part.open_fs() else { continue };
    let flags = DirWalkFlags::ALLOC | DirWalkFlags::UNALLOC | DirWalkFlags::RECURSE;
    fs.dir_walk(fs.root_inode(), flags, |file, path| {
        if let Some(name) = file.name() {
            println!("{path}{} deleted={}", name.name(), !name.is_allocated());
        }
        Walk::Continue
    })?;
}
```

`tsk::discover` finds all file systems of an image (partitions, APFS pools, file system without
partition table). The examples in `tsk/examples` rebuild TSK tools on top of the API
(`mmls`, `fls`, `icat`, `istat`, `fsstat`, `img_stat`):

```sh
cargo run --example fls -- disk.raw 2048
```

### Coverage

- Images: raw/split, E01 (libewf), VMDK, VHD, AFF; image verification (E01 hashes); images from
  any Rust `Read + Seek` or `ImageSource` (`Image::from_reader`, `Image::from_source`)
- Volume systems: DOS/MBR, GPT, BSD, Sun, Mac including unallocated gaps and table entries
- Pools: APFS containers and LVM, volumes, encrypted APFS volumes (password), unallocated runs
- File systems: NTFS, FAT12/16/32, exFAT, ext2/3/4, HFS+, APFS, ISO9660, UFS, YAFFS2, BitLocker
  (password/recovery key)
  - files by path or metadata address, directories, recursive directory walks including
    deleted names and `$OrphanFiles`; callers that walk all directories themselves hand
    libtsk the names they found (`FileSystem::set_inum_named`), so that the orphan search
    does not walk them again
  - metadata walks (all/deleted/orphan entries), block walks and allocation status
    (unallocated space)
  - attributes (NTFS ADS, resident data, data runs, initialized/allocated size), slack space,
    reading deleted files, file block maps
  - MACB times with nanoseconds, NTFS `$FILE_NAME` times and names, ext deletion time, HFS
    backup time, owner SID, MD5/SHA-1
  - block → file (`find_block_owners`), metadata → names (`find_names`), `fsstat`/`istat` reports
- Handles without lifetimes: `SharedFileSystem` keeps its image (`Arc<Image>`) and pool alive,
  e.g. for per-thread handle pools
- Hash databases: NSRL, md5sum, EnCase, HashKeeper, TSK SQLite (create, index, lookup, add)

Not wrapped (available raw in `tsk-sys`): ext3/4 journal walks (`jopen`/`jblk_walk`/
`jentry_walk` function pointers in `TSK_FS_INFO`) and the printing tool functions
(`tsk_fs_fls`, `tsk_fs_ils`, ...). The C++ classes (`TskAuto`, `TskDb`) are not part of the C API.

### Threads

`Image`, `VolumeSystem`, `Pool`, `FileSystem` and `HashDb` are `Send + Sync`: libtsk is built
with `TSK_MULTITHREAD_LIB` and guards their shared state with internal locks, as used by
Autopsy's parallel ingest. `File` and `Dir` are `Send` but not `Sync` (loading attributes
modifies them); open one per thread. TSK errors are kept per thread.

### Notes on libtsk 4.15

- `tsk_fs_open_pool` / `tsk_fs_open_pool_decrypt` are declared in `tsk_fs.h` but not
  implemented; they are left out of the bindings. `Pool::open_fs` opens the file system on the
  pool volume image instead (as `TskAuto` does).
- On Windows the report functions (`fsstat`, `istat`) print UTF-16; `fsstat_report` and
  `istat_report` decode it.

### Changes in the sleuthkit fork

The package is built from a fork of The Sleuth Kit with these changes to libtsk 4.15
(package 4.15.0.3 or later is required; the build checks it, `tsk::package_version()` tells
which one is linked):

- `tsk_fs_dir_set_inum_named`: sets the list of unallocated metadata entries that have a
  name, which the orphan search otherwise builds with a walk of all directories.
- Large directories (256 names and more) get a hash index by metadata address for the
  duplicate checks in `tsk_fs_dir_add` and `tsk_fs_dir_contains`, which were quadratic in
  the directory size (seconds for a directory with 60,000 entries); the name buffer grows
  geometrically.
- `tsk_fs_dir_get` no longer drops the metadata of deleted NTFS files: NTFS already compares
  the sequence numbers when loading, allowing for the higher sequence of a deleted MFT entry,
  as `tsk_fs_dir_walk` does.
- FAT and exFAT times are local wall-clock times. libtsk converted them with `mktime()`, in
  the time zone of the computer running the analysis, and dropped years after 2037. They are
  now counted as if they were UTC (the wall-clock time as stored), up to 2107. exFAT's UTC
  offset fields are still not applied.
- ISO 9660 recording times apply their offset to GMT instead of the local time zone of the
  computer running the analysis.

## Tests

`cargo test` runs tests against FAT images created at test time (with a deleted file, an MBR
and an image served from Rust). Real images are walked by `tests/images.rs` when
`TSK_TEST_IMAGES` points to a directory with images:

```sh
TSK_TEST_IMAGES=D:\testimages cargo test --test images -- --nocapture
```

The generated test images can be written out to compare the examples with the native TSK
tools: `TSK_TEST_OUT=<dir> cargo test --test fat dump -- --ignored`.
