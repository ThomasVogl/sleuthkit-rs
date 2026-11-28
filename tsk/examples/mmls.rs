//! Lists the partition table of an image, like `mmls`.
//!
//! Usage: mmls <image> [<segment>...]

use tsk::{Image, ImageType, PartitionFlags, VolumeSystem};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let paths: Vec<String> = std::env::args().skip(1).collect();
    if paths.is_empty() {
        return Err("usage: mmls <image> [<segment>...]".into());
    }
    let image = Image::open_segments(&paths, ImageType::DETECT, 0)?;
    let vs = VolumeSystem::open(&image, 0)?;
    println!("{}", vs.vs_type().description());
    println!("Offset Sector: {}", vs.offset() / u64::from(vs.block_size()));
    println!("Units are in {}-byte sectors\n", vs.block_size());
    println!("      Slot      Start        End          Length       Description");
    for part in vs.partitions() {
        let slot = if part.flags().contains(PartitionFlags::META) {
            "Meta".to_string()
        } else if part.is_allocated() {
            format!("{:03}:{:03}", part.table_num(), part.slot_num())
        } else {
            "-------".to_string()
        };
        println!(
            "{:03}:  {:<8}  {:010}   {:010}   {:010}   {}",
            part.addr(),
            slot,
            part.start(),
            part.start() + part.len().saturating_sub(1),
            part.len(),
            part.description()
        );
    }
    Ok(())
}
