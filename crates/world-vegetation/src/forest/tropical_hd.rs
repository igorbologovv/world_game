//! Demo meshes assigned to existing tropical placement slots.

use std::path::{Path, PathBuf};

use super::{Species, library, packed_models};

pub(super) fn enabled() -> bool {
    std::env::var("IGOR_TROPICAL_HD").as_deref() == Ok("1")
}

pub(super) fn validate_render_mode() -> Result<(), String> {
    if enabled()
        && (packed_models::enabled()
            || std::env::var("IGOR_POINT_FOREST").as_deref() == Ok("0")
            || std::env::var("IGOR_PROCEDURAL_POINTS").as_deref() == Ok("0")
            || std::env::var("IGOR_DENSE_POINTS").as_deref() != Ok("60000000"))
    {
        return Err("IGOR_TROPICAL_HD=1 requires PROC4 with IGOR_DENSE_POINTS=60000000".into());
    }
    Ok(())
}

pub(super) fn model_path(species: Species, variant: usize) -> Option<PathBuf> {
    if !enabled() {
        return None;
    }
    let file = match (species, variant) {
        (Species::Palm, 0) => "coconut.glb",
        (Species::Jungle, 1) => "island-tree.glb",
        _ => match library::asset(species, variant)?.path {
            "library/bigleaf-mahogany/tree_0" => "banyan.glb",
            "library/breadfruit/tree_0" => "pachira.glb",
            "library/kapok/tree_0" => "banana.glb",
            _ => return None,
        },
    };
    Some(Path::new(".igor-cache/colibri-tropical-hd/models").join(file))
}
