//! Ordered model IDs from Igor's lexicographically sorted LOD0 asset paths.

use std::{
    fs::File,
    path::{Path, PathBuf},
    sync::OnceLock,
};

use super::{library, Species};

pub(super) const POINTS: usize = 60_000_000;
pub(super) const PAGE_POINTS: usize = 8_388_608;
pub(super) const PAGE_BLOCKS: usize = 65_535;
const CACHE_DIRECTORY: &str = "v1-b13f14fbf0eab8bc-n60000000-p8388608-b65535";

// The IGP v1 header has no model ID. Pin each numbered file to its source mesh
// using the BLAKE3 digest of the original cache file.
pub(super) const MODELS: [(&str, &str); 16] = [
    (
        "hero_oak/igor/oak_lod0.glb",
        "02ae77436e05bd4761a19291a15520488722ef8a78a329f16731cab528271890",
    ),
    (
        "vegetation/coconut_palm/tree_lod0.glb",
        "c2ef299494b6ee96c81d0f3a78ca988e402b961d69ff52f57959a14ede77d83c",
    ),
    (
        "vegetation/library/american-sycamore/tree_0_lod0.glb",
        "921da210122ed833aa9793e9c6733d9cbf549920be9a78d817af4e8db3b7485c",
    ),
    (
        "vegetation/library/american-sycamore/tree_1_lod0.glb",
        "ea6476077b8668be3589ed1e5a08ef7c9086a566c747fd98aacada7bb1a8ac45",
    ),
    (
        "vegetation/library/bigleaf-mahogany/tree_0_lod0.glb",
        "b58efba83270bda7601a4659642d2590fd35a320f9a441321ad83e8030aed55a",
    ),
    (
        "vegetation/library/bigleaf-mahogany/tree_1_lod0.glb",
        "71687de191b824fffcad6652acd5706fb0585f1f50cab80d840c12271c51fad2",
    ),
    (
        "vegetation/library/breadfruit/tree_0_lod0.glb",
        "b392fb938e7a6143ea8a748185612e02c52b189760905cfd6a546045e0878679",
    ),
    (
        "vegetation/library/breadfruit/tree_1_lod0.glb",
        "d53c6aacf76a1c4fa29351f1ed811ace3e1d7f03f1bae16d31cd662036c01625",
    ),
    (
        "vegetation/library/canary-island-palm/tree_0_lod0.glb",
        "cb6a2e5dd55f00b0493bd046ae7939e9f92e548d712ddaf056984491a70aa8c2",
    ),
    (
        "vegetation/library/canary-island-palm/tree_1_lod0.glb",
        "20ef9e0818ef46367f4028be3a897b5303b3397344ab4e4c0332336ce781c261",
    ),
    (
        "vegetation/library/colorado-blue-spruce/tree_0_lod0.glb",
        "c6bb3b525ddee0a06304d9f543bc8677e6bdfa707644207e5a7bc11cdcfb09c8",
    ),
    (
        "vegetation/library/colorado-blue-spruce/tree_1_lod0.glb",
        "93d83b102765b26a48f8fc59fc15a556c002baa0fcc7a17fea22a9fb895214e3",
    ),
    (
        "vegetation/library/date-palm/tree_0_lod0.glb",
        "595606c73d71c87348b848c0632d17a6bb7740c23000dab1d8bcfedc3aab9f72",
    ),
    (
        "vegetation/library/date-palm/tree_1_lod0.glb",
        "b65212244a167c68d1cc1d755ef3c44c03746b3f5678425cc16cafcf27316064",
    ),
    (
        "vegetation/library/desert-ironwood/tree_0_lod0.glb",
        "4839597a1ed0e1662f5d23f226640a2c7db847b4727a8e39e0894f43cd950bd1",
    ),
    (
        "vegetation/library/desert-ironwood/tree_1_lod0.glb",
        "df9e65a27cd49ac68511287181748aade1d3cc342889b7ad26da5f5db378f9c9",
    ),
];

pub(super) fn model_index(species: Species, variant: usize) -> Option<usize> {
    match (species, variant) {
        (Species::Oak, 0) => Some(0),
        (Species::Palm, 0) => Some(1),
        _ => {
            let asset = library::asset(species, variant)?;
            MODELS.iter().position(|(path, _)| {
                path.strip_prefix("vegetation/")
                    .and_then(|path| path.strip_suffix("_lod0.glb"))
                    == Some(asset.path)
            })
        }
    }
}

pub(super) fn enabled() -> bool {
    static ENABLED: OnceLock<bool> = OnceLock::new();
    *ENABLED.get_or_init(|| {
        std::env::var("IGOR_PACKED_60M").as_deref() == Ok("1")
            || std::env::var_os("IGOR_PACKED_60M_CACHE").is_some()
    })
}

pub(super) fn directory() -> Result<PathBuf, String> {
    if let Some(path) = std::env::var_os("IGOR_PACKED_60M_CACHE") {
        return Ok(path.into());
    }
    let home = std::env::var_os("HOME")
        .ok_or("set IGOR_PACKED_60M_CACHE to the existing Igor cache directory")?;
    Ok(PathBuf::from(home)
        .join("Igor_renderer/.igor-cache/packed")
        .join(CACHE_DIRECTORY))
}

pub(super) fn verified_cache(dir: &Path, id: usize, expected: &str) -> Result<PathBuf, String> {
    let path = dir.join(format!("model-{id:03}.igp"));
    let file = File::open(&path).map_err(|error| format!("{}: {error}", path.display()))?;
    let mut hash = blake3::Hasher::new();
    hash.update_reader(file)
        .map_err(|error| format!("{}: {error}", path.display()))?;
    if hash.finalize().to_hex().as_str() != expected {
        return Err(format!(
            "{} does not match cache model {id}",
            path.display()
        ));
    }
    Ok(path)
}
