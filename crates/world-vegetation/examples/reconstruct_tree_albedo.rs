use std::{error::Error, path::PathBuf, thread};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args_os().skip(1);
    let usage =
        "usage: reconstruct_tree_albedo <preview|pack> <raw-cache-directory> <output-directory>";
    let task = args.next().ok_or(usage)?;
    let source = PathBuf::from(args.next().ok_or(usage)?);
    let output = PathBuf::from(args.next().ok_or(usage)?);
    if args.next().is_some() {
        return Err(usage.into());
    }
    match task.to_str() {
        Some("preview") => igor_renderer::las_import::albedo::reconstruct(
            &source.join("samples.iglas"),
            &output,
            thread::available_parallelism()?.get(),
        ),
        Some("pack") => igor_renderer::las_import::albedo::rebuild(&source, &output),
        _ => Err(usage.into()),
    }
}
