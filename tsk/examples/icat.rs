//! Writes the content of a file to stdout, like `icat`.
//!
//! Usage: icat <image> <inode>[-<type>[-<id>]] [offset in sectors] [--slack]

use std::io::Write;

use tsk::{AttrType, FileSystem, Image};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let slack = args.iter().any(|a| a == "--slack");
    let args: Vec<&String> = args.iter().filter(|a| *a != "--slack").collect();
    if args.len() < 2 {
        return Err("usage: icat <image> <inode>[-<type>[-<id>]] [offset in sectors] [--slack]".into());
    }
    let image = Image::open(args[0])?;
    let offset: u64 = args.get(2).map(|s| s.parse()).transpose()?.unwrap_or(0);
    let fs = FileSystem::open(&image, offset * u64::from(image.sector_size()))?;

    let mut parts = args[1].split('-');
    let inode: u64 = parts.next().unwrap_or_default().parse()?;
    let attr_type: Option<i32> = parts.next().map(str::parse).transpose()?;
    let attr_id: Option<u16> = parts.next().map(str::parse).transpose()?;

    let file = fs.open_file_meta(inode)?;
    let reader = match attr_type {
        Some(t) => file.attribute(AttrType(t), attr_id)?.reader(),
        None => file.reader(),
    };
    let mut reader = if slack { reader.with_slack() } else { reader };
    let mut out = std::io::stdout().lock();
    std::io::copy(&mut reader, &mut out)?;
    out.flush()?;
    Ok(())
}
