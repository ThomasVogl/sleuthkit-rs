//! Shows the details of a metadata entry, like `istat`, followed by the
//! times, names, attributes and data runs as seen through the Rust API.
//!
//! Usage: istat <image> <inode> [offset in sectors]

use tsk::{FileSystem, Image};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let usage = "usage: istat <image> <inode> [offset in sectors]";
    let image = Image::open(args.next().ok_or(usage)?)?;
    let inode: u64 = args.next().ok_or(usage)?.parse()?;
    let offset: u64 = args.next().map(|s| s.parse()).transpose()?.unwrap_or(0);
    let fs = FileSystem::open(&image, offset * u64::from(image.sector_size()))?;

    print!("{}", fs.istat_report(inode, 0, 0, false)?);

    let file = fs.open_file_meta(inode)?;
    println!("\n--- Rust API ---");
    if let Some(meta) = file.meta() {
        println!("mode: {}  size: {}  seq: {}", meta.mode_string(), meta.size(), meta.seq());
        println!("created:  {:?}", meta.created().to_system_time());
        println!("modified: {:?}", meta.modified().to_system_time());
        println!("accessed: {:?}", meta.accessed().to_system_time());
        println!("changed:  {:?}", meta.changed().to_system_time());
        if let Some(fn_times) = meta.ntfs_file_name_times() {
            println!("$FILE_NAME: {fn_times:?}");
        }
        for name in meta.names() {
            println!("name: {} (parent {}-{})", name.name, name.parent_addr, name.parent_seq);
        }
    }
    if let Some(sid) = file.owner_sid() {
        println!("owner: {sid}");
    }
    for attr in file.attributes() {
        println!("{attr:?}");
        for run in attr.runs() {
            println!("    run: offset {} addr {} len {} {:?}", run.offset, run.addr, run.len, run.flags);
        }
    }
    Ok(())
}
