# Planetary PROC4 tree library experiment

The default point-forest path uses the upstream PROC4 shared recipe builder,
thresholded texture alpha masks, and RGB565 owner color. The host retains its
planetary quaternion transforms, floating origin, camera projection/jitter,
reverse-Z depth composition, chunk streaming and existing Hi-Z traversal.
Directional IDX/seed traversal from the standalone viewer is not included.

Each original or authored library model gets a single shared descriptor table
(256 palette entries followed by recipes), referenced by all its LODs and pages.
Tables are per model to stay within storage binding limits as the catalog grows.
The source is sampled on the GPU; no dense per-model point binaries are created
in PROC4. The 60 authored GLBs contain independently generated skeletons, so this
shares recipes across instances and LODs, not geometric branches across species.
The existing 13 stock + 60 library variants, climate rules, placement and source
geometry are retained. The renderer still imports mesh source assets; PROC4
renders the trees as points rather than rasterizing their triangles.

```sh
IGOR_POINT_FOREST=1 IGOR_PROCEDURAL_POINTS=4 IGOR_DENSE_POINTS=6000000 cargo run --release -p world-client
```

All models use the same virtual sample count by default in PROC4.
IGOR_LIBRARY_DENSE_POINTS can independently override the library count.
After checking budget and quality, try IGOR_DENSE_POINTS=60000000.
IGOR_ALPHA_MASK_RES defaults to 512; IGOR_GPU_BUDGET_MIB defaults to 4096.
The old packed path is explicit with IGOR_PROCEDURAL_POINTS=0; the old mesh
baseline is explicit with IGOR_POINT_FOREST=0. Other nonzero procedural values
select PROC4. Point failures never silently switch to mesh rendering.

F8 shows the active forest renderer and submitted stock/library instance and
unique model counts (before GPU block/pixel culling). Distant terrain canopy and
other vegetation are separate existing systems. Check all biomes, including
snow and palms; one biome should not display all 73 models.

Validation: run cargo check -p world-client, cargo test --manifest-path
vendor/igor-renderer/Cargo.toml, then verify actual WGSL/device validation,
alpha foliage, wind, shadows, depth against terrain, and frame-time/GPU memory.
The upstream standalone performance numbers do not establish planetary performance.
