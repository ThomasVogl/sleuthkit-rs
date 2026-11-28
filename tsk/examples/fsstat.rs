//! Shows file system details, like `fsstat`.
//!
//! Usage: fsstat <image> [offset in sectors]

use tsk::{FileSystem, Image};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args = std::env::args().skip(1);
    let image = Image::open(args.next().ok_or("usage: fsstat <image> [offset in sectors]")?)?;
    let offset: u64 = args.next().map(|s| s.parse()).transpose()?.unwrap_or(0);
    let fs = FileSystem::open(&image, offset * u64::from(image.sector_size()))?;
    print!("{}", fs.fsstat_report()?);
    Ok(())
}
