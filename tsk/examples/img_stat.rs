//! Shows image details and all file systems found in the image.
//!
//! Usage: img_stat <image> [--verify] [--password <password>]

use tsk::{Image, discover};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let path = args.first().ok_or("usage: img_stat <image> [--verify] [--password <password>]")?;
    let password = args.iter().position(|a| a == "--password").and_then(|i| args.get(i + 1));
    let image = Image::open(path)?;
    println!("TSK {}", tsk::version());
    println!("Image type: {} ({})", image.image_type().name(), image.image_type().description());
    println!("Size: {} bytes, sector size {}", image.size(), image.sector_size());
    for segment in image.segments() {
        println!("Segment: {}", segment.display());
    }
    if args.iter().any(|a| a == "--verify") {
        let result = image.verify(|percent, _| eprint!("\rverifying {percent}%"))?;
        eprintln!();
        println!("Verification: {result:?}");
    }
    discover(&image, password.map(String::as_str), |location, fs| match fs {
        Ok(fs) => println!("{location:?}: {fs:?}"),
        Err(e) => println!("{location:?}: error: {e}"),
    })?;
    Ok(())
}
