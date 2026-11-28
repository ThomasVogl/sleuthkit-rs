//! Walks real disk images (NTFS, E01, GPT, APFS, ...) from the directory in
//! $TSK_TEST_IMAGES: every file system is discovered, every file listed and
//! read. Skipped when the variable is not set.

use std::path::PathBuf;

use tsk::{DirWalkFlags, Image, Walk};

fn images() -> Vec<PathBuf> {
    let Some(dir) = std::env::var_os("TSK_TEST_IMAGES") else {
        eprintln!("TSK_TEST_IMAGES not set, skipping");
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.is_file())
        // Only the first segment of split images
        .filter(|p| {
            let ext = p.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
            !(ext.len() == 3 && (ext.starts_with('e') || ext.starts_with('s')) && ext != "e01" && ext[1..].parse::<u32>().is_ok())
                && !(ext.len() == 3 && ext.parse::<u32>().is_ok_and(|n| n > 1))
        })
        .collect();
    paths.sort();
    paths
}

#[test]
fn walk_all_images() {
    for path in images() {
        let Ok(image) = Image::open(&path) else {
            eprintln!("{}: not an image", path.display());
            continue;
        };
        let mut file_systems = 0;
        tsk::discover(&image, None, |location, fs| {
            let fs = match fs {
                Ok(fs) => fs,
                Err(e) => {
                    eprintln!("{}: {location:?}: {e}", path.display());
                    return;
                }
            };
            file_systems += 1;
            let (mut files, mut bytes, mut errors) = (0u64, 0u64, 0u64);
            let flags = DirWalkFlags::ALLOC | DirWalkFlags::UNALLOC | DirWalkFlags::RECURSE;
            fs.dir_walk(fs.root_inode(), flags, |file, _| {
                files += 1;
                if file.meta().is_some_and(|m| m.meta_type() == tsk::MetaType::REG) {
                    for attr in file.attributes() {
                        let _ = attr.runs();
                    }
                    match file.read_to_vec() {
                        Ok(data) => bytes += data.len() as u64,
                        // Deleted files are often not recoverable
                        Err(_) => errors += 1,
                    }
                }
                Walk::Continue
            })
            .unwrap();
            eprintln!(
                "{}: {location:?}: {:?}: {files} names, {bytes} bytes read, {errors} unreadable",
                path.display(),
                fs.fs_type()
            );
            assert!(files > 0);
        })
        .unwrap();
        assert!(file_systems > 0, "{}: no file system found", path.display());
    }
}
