# Planet Plant DNA pilot

Opt-in near-field source for the existing point vegetation renderer. No new planetary draw pass. The original viewer and cache experiment remain unchanged. The 40 base DNA descriptions are shared among the three placement variants of each species. Existing scale, orientation, wind, ecology and distant handoff are retained. The far cluster still uses 32 conventional CPU-baked preview points per variant; other background cover, high-detail woodland ferns and fauna remain legacy. Missing or invalid DNA falls back to the existing point source with a warning, not a triangle draw.

From repo root:

```sh
python tools/plant_dna_compile.py --all
python tools/plant_dna_pack.py
cargo check --locked -p world-client
IGOR_PLANT_DNA=1 IGOR_PLANT_POINTS=1 IGOR_PLANT_GPU_STATS=1 cargo run --release --locked -p world-client
```

Add the three flags to your normal planet launch configuration rather than replacing your other renderer options. The default DNA directory is target/colibri-plant-dna (override IGOR_PLANT_DNA_DIR). Startup logs list each loaded DNA species; the plant stats report generated points per frame. With a stationary view, generation should eventually settle to zero; turn or approach to request new prefixes.

The binary PDN1 format stores 256-byte surface spans with cumulative area ranks, conservative bounds and maximum count. Compute reconstructs only missing power-of-two prefixes into the existing cache's 16-byte point records. Reuses all resident records across instances and frames. Allocation reserves the maximum per species (at most 262144 points) and DNA refuses additional pages above the existing 512 MiB soft target; legacy allocations can still exceed that target. The shared per-frame 8 MiB generation/upload work budget counts generated record bytes. CPU uploads coefficient buffers on misses, not expanded near-field positions. Sampling is deterministic with a bit-reversal area-domain prefix and hash-based local surface coordinates, not exact area-uniform sampling inside each span. No camera prediction is added in this pilot; existing offscreen active model protection remains. The PointList draw uses existing depth, lighting, and wind; it differs from the viewer's disc footprints, so grazing-angle coverage and near quality need verification. The Rust/WGSL compile and planetary Vulkan run are not verified here.
