//! Lists file names recursively with their parent path, like `fls -r -p`
//! (allocated and deleted names).
//!
//! Usage: fls <image> [offset in sectors]

use tsk::{AttrType, DirWalkFlags, File, FileSystem, Image, Walk};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let path = args.next().ok_or("usage: fls <image> [offset in sectors]")?;
    let offset: u64 = args.next().map(|s| s.parse()).transpose()?.unwrap_or(0);
    let image = Image::open(path)?;
    let fs = FileSystem::open(&image, offset * u64::from(image.sector_size()))?;
    let flags = DirWalkFlags::ALLOC | DirWalkFlags::UNALLOC | DirWalkFlags::RECURSE;
    fs.dir_walk(fs.root_inode(), flags, |file, path| {
        print_entry(file, path);
        Walk::Continue
    })?;
    Ok(())
}

fn print_entry(file: &File<'_>, path: &str) {
    let Some(name) = file.name() else { return };
    if name.is_dot() {
        return;
    }
    let types = format!("{}/{}", name.name_type().letter(), file.meta().map_or("-", |m| m.meta_type().letter()));
    let deleted = if name.is_allocated() { "" } else { "* " };
    if !file.fs_type().is_ntfs() {
        println!("{types} {deleted}{}:\t{path}{}", name.meta_addr(), name.name());
        return;
    }
    // NTFS: address with attribute type and id, one line per data stream
    let mut printed = false;
    for attr in file.attributes().iter().filter(|a| a.attr_type() == AttrType::NTFS_DATA) {
        let stream = attr.name().filter(|n| n != "$Data").map(|n| format!(":{n}")).unwrap_or_default();
        println!(
            "{types} {deleted}{}-{}-{}:\t{path}{}{stream}",
            name.meta_addr(),
            attr.attr_type().0,
            attr.id(),
            name.name()
        );
        printed = true;
    }
    if !printed {
        let suffix = file.default_attribute().map(|a| format!("-{}-{}", a.attr_type().0, a.id())).unwrap_or_default();
        println!("{types} {deleted}{}{suffix}:\t{path}{}", name.meta_addr(), name.name());
    }
}
