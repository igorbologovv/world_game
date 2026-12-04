# Colibri Procedural Surfel Cache V1

This standalone Vulkan benchmark uses a metre grid, analytic moss and litter geometry, and a bounded GPU cache. It lives alongside the existing Surface Compiler and the planetary and point renderers.

## Build and launch

Run from the repository root.

```sh
export CARGO_TARGET_DIR=target/colibri-surfel-cache
cargo build --release --locked --manifest-path experiments/colibri-surfel-cache/Cargo.toml
cargo test --release --locked --offline --manifest-path experiments/colibri-surfel-cache/Cargo.toml

bench=target/colibri-surfel-cache/release/colibri-surfel-cache
"$bench" --mode cached --terrain 20 --coverage 90 --cache-mib 128
```

Use WASD to move, Shift to run, drag to look, C to crouch, T to switch day and night, and Escape to close. Keys 1 through 5 start the stationary, walking, running, rotation and revisit paths. Arrow keys also control the camera direction. Pass `--vsync` for display-synchronized presentation.

```sh
bench=target/colibri-surfel-cache/release/colibri-surfel-cache
reports=target/colibri-surfel-cache/reports

for mode in cached uncached triangles; do
  "$bench" --headless --mode "$mode" --terrain 200 --coverage 90 \
    --cache-mib 64 --width 1920 --height 1080 --path suite \
    --warmup 120 --frames 360 --json "$reports/$mode-200.json"
done

"$bench" --headless --mode cached --terrain 200 --coverage 90 \
  --cache-mib 64 --path rotate --no-prediction --warmup 120 --frames 360 \
  --json "$reports/reactive-200.json"

"$bench" --headless --terrain 20 --coverage 98 --eye-height 0.34 \
  --path stationary --warmup 85 --frames 32 --no-overlay \
  --capture "$reports/moss-close.png"
```

Terrain sizes are 5, 20, 50, 100 and 200 metres. Coverage presets are 30%, 60%, 90% and 98%. Cache capacities are 64, 128, 256, 512 and 1024 MiB. The fine botanical tier increases page size to 1 MiB: use 256 MiB or more for the 180-patch visibility cap; smaller pools may show the coarse fallback. The page size is fixed per patch, even for coarse prefixes. A future allocator could decouple coarse and fine page capacities. `--seed` selects the field and the profile variations. The percentages calibrate the common five-metre region. The report also includes the sampled coverage over the selected world. The seed and calibrated field give the same placement in the overlap between terrain sizes.

## Geometry and residency

The mathematical inputs follow the signed-grid hash, warped humidity, spiral shoot, cambered leaf, tapered stem, grass bend and forked twig profiles in `tools/colibri_moss_description.py`, `tools/colibri_moss_surface.py`, and `tools/colibri_surface_compiler.py`. V1 uses its own seeded morphotype parameters and a band-limited terrain bed. The precomputation stores width, bow and slope profiles, rank-domain offsets, turn bases, pigments and a small periodic felt texture. It samples no GLB or Blender output. The triangle comparison alone builds a conventional static mesh library and draws indexed instances at the same seeded roots.

A record stores quantized patch-local position, height and physical radius, octahedral normal, tangent direction, material, local occlusion, pigment and roughness in 16 bytes. Each one-metre patch has 1,024 anchors and nested prefixes of 1,024, 4,096, 20,480 and 65,536 record slots. Layers 16 through 19 refine the 48 litter anchors to 100 possible samples each; layers 20 through 63 refine the 960 moss anchors to 60 possible samples each. Litter uses the original Python LOD0 species dimensions, seeded curvature, lobes, asymmetric wrinkles and rib, with precomputed control rows and direct piecewise surface evaluation. The petiole is a sparse tapered tube approximation. Moss uses the Python shoot equations, including 28 interleaved membrane parts for creeping shoots and tapered stems for upright shoots. The default 12 morphotype coefficient sets are precomputed from the Python seed; other seeds use a documented deterministic approximation. The GPU evaluates the individual leaf membranes and tube segments on a cache miss. Roots use the exact piecewise-linear height of the rendered fallback terrain, preventing mismatches between the continuous field and its coarse mesh. The coarse carpet proxy fades as the fine parts resolve. Placement density, texture material and sparse surfel sampling are still approximations, not a reproduction of the complete Blender scene. The compute shader generates the selected prefix on a miss. An upgrade writes just the suffix when the previous reference has completed. The high tier serves lower requests directly. The renderer uses the same octahedral normal convention and stable dither as the existing point and plant streams. It draws the new cache buffers through the benchmark's own surfel pipeline.

The cache uses 1 MiB pages grouped into storage-buffer banks of at most 128 MiB. The allocations are made at startup. Residency is keyed by world patch coordinates and the highest completed tier. Capacity is independent of terrain size. Visibility requests use the actual frustum, a coarse safety region, and three predicted poses based on linear and angular velocity. Visible and safety requests can reclaim speculative pages once queue fences and hysteresis permit. The default frame budgets are 12 patch jobs and 131,072 record slots, with a tighter cap on speculative jobs. The runner waits on the actual Vulkan submission before a referenced page becomes eligible for reuse.

The continuous opaque terrain bed provides coverage while a patch or tier is pending. The renderer gradually introduces a resident patch and blends successive sample layers using a fixed dither. Surfels write depth before the terrain material pass. Local cavity occlusion and material color are independent of sun direction. The only directional lighting is evaluated from the live sun vector. No microvegetation shadow map pass is used.

## Measurements

The overlay and JSON separate the hypothetical fully expanded 16-byte surfel grid, selected and resident record slots, and physical allocations. Selected and resident bytes include empty slots in the relevant prefixes. The GPU counter counts active reconstructed records. Triangle mode reports its instance records and uses a separate fixed placement pool. In uncached mode, visible surfels are generated each frame into 180 MiB of fixed scratch. Vulkan heap usage is optional. When the driver exposes no usable budget counter, the overlay shows wgpu buffer and texture allocations and the physical device-local capacity separately.

The headless runner measures serial submission-to-completion frame latency, including CPU planning and GPU work, and records timestamp-query reconstruction and draw durations separately. Script inputs advance by 1/60 s per sample. Each path gets an independent warmup at its starting pose. Window presentation is outside these headless measurements. The workloads use a bounded visibility budget of 180 detailed patches with an opaque terrain fallback beyond the budget.

Before the leaf and moss fidelity changes, at 1920 × 1080 on the Radeon RX 6750 XT with RADV Mesa 26.3.1, the 200 m, 90% coverage test completed all five paths in each mode. The 64 MiB cached run measured zero stationary reconstruction after warmup and zero visible patches waiting in the measured motion frames. The uncached mode had lower moving-frame latency in this workload. Prediction reduces demand misses at an added CPU and offscreen work cost. These results validate the standalone budget and timing target. The surfel appearance still reads as procedural in close views and needs a separate visual acceptance pass for cinematic use.
