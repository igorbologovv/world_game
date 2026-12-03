use std::{error::Error, path::PathBuf, thread};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let usage = "usage: import_las <cache-directory> <scan.las> [scan.las ...]";
    let cache = PathBuf::from(args.next().ok_or(usage)?);
    let scans: Vec<_> = args.map(PathBuf::from).collect();
    if scans.is_empty() {
        return Err(usage.into());
    }
    let workers = thread::available_parallelism()?.get().min(12);
    for path in scans {
        igor_renderer::las_import::prepare(&path, &cache, workers)?;
    }
    Ok(())
}
