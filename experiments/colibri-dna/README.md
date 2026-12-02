# Colibri DNA tree demo

This standalone wgpu window compares parametric Hero Oak wood with the checked-in Colibri PROC4 renderer. Both modes use the same flat ground, camera, wood-only source asset and tree placements. Press **Tab** to switch modes in place.

![Colibri DNA window showing Hero Oak with live statistics](benchmarks/window.jpg)

## Run

From the repository root, use a Vulkan driver and an X11 or XWayland session. The overlay finds DejaVu Sans Mono in the standard Arch and Debian font directories. Set `COLIBRI_FONT` to use another TTF file.

```bash
cargo run --release --locked --manifest-path experiments/colibri-dna/Cargo.toml
```

The window opens on one tree. Use `-- --count 10000` to open the forest or `-- --mode proc4 --count 100` to begin with the reference renderer. `--help` lists the options. `--tree DIR` loads another pair of PTRE/PTUV files. For an alternate asset, `--source GLB` supplies the wood reference and `--bark DIR` supplies `albedo.png` and `normal.png`.

| Control | Action |
| --- | --- |
| `1`–`5` | 1, 100, 1,000, 7,000 or 10,000 trees, with the corresponding overview |
| `Tab` | DNA / PROC4 |
| `WASD`, `Q/E` | Fly forward, sideways or vertically |
| Right mouse drag or arrows | Look around |
| `Shift`, wheel | Move faster or dolly along the view |
| `F1`, `F2` | Overview or close bark inspection |
| `L`, `H` | LOD and directional shadows |
| `C`, `T`, `R` | DNA frustum culling, bark textures and normal-map shading |
| `-` / `=`, `[` / `]` | DNA axial and circumferential sampling limits |
| `,` / `.` | Point budget preset from 0.5 to 8 million |
| `B`, `P` | DNA skeleton or fixed-size point view |
| `Esc` | Close |

## CPU and GPU work

**CPU.** The loader reads the versioned 40-byte segment records and 20-byte UV records. It follows parent links to derive shared bisector and UV frames, quantizes the endpoint frames and ranks the segments for five projected-size tiers. Each frame, the CPU culls and assigns whole trees, divides the hard DNA sample budget across the tiers, and uploads compact placements and indirect draw bounds. Disabling LOD uses full density as the requested quality. The hard budget still limits how many segments each tree receives at high instance counts.

**GPU.** A compute pass tests conservative segment bounds and writes an 8-byte job containing a placement and segment ID for each accepted segment. The render pass derives sample position, surface normal and UV directly from the segment and sample indices. It rasterizes each sample as an oriented, depth-tested disk on a procedural quad. The quads exist only as raster primitives in the shader. Each species uses one shared cylinder template, and there is no position buffer for the generated samples. The same evaluator supplies approximate end caps and Hero Oak’s single derived junction sphere. An optional 2,048² local sun map shades the ground and wood.

**Reference.** The demo passes the original GLB wood triangles, vertex normals, albedo and UVs to the existing public `igor_renderer::PointRenderer` API. It uses the PROC4 shared recipes, spatial LOD and fused depth/owner path on the test GPU. The GLB normalization is undone in the placement transforms so both modes have the same size and orientation. PROC4 keeps its production visibility and point-selection behavior. The demo has its own recipe cache at `.igor-cache/colibri-dna-proc4`.

The overlay reports wall frame time and FPS, CPU preparation and one-time scene setup, GPU stage times when timestamp queries are available, tree counts, GPU-accepted DNA segments, sample sites, budget and memory. The tree count is from conservative CPU visibility and admission. Segment and joint counters come from the indirect draw records through asynchronous readback. The GPU executes sample generation inside the tree raster pass, so **gen+raster** is a combined time. PROC4 reports selected recipe samples before internal GPU rejection. Its compute number covers point visibility, generation and resolve. Both modes include the shared ground pass in their raster/composite number.

### Memory at 1280 × 720

| Allocation | Size |
| --- | ---: |
| Shared DNA geometry and UV input | 79,584 B |
| Shared GPU DNA template, 1,327 × 80 B | 106,160 B |
| DNA frame buffers, including fixed job capacity and stats | 10,987,756 B |
| Scene depth and directional shadow textures | 20,463,616 B |
| Bark albedo and normal mip chains | about 1.33 MiB |

Frame buffers cover the maximum configured budget and stay fixed across the five counts. The table excludes the swapchain, overlay texture, driver overhead and PROC4 allocations. The existing PROC4 renderer logs **36.7 MiB** of static allocations for this wood reference, including its atlas and internal resources. That number has a wider scope than the shared DNA template.

## RX 6750 XT benchmark

| Trees | DNA samples | DNA CPU / GPU (ms) | DNA frame (ms) | PROC4 selected | PROC4 CPU / GPU (ms) | PROC4 frame (ms) |
| ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| 1 | 169,856 | 0.007 / 0.287 | 0.448 | 265,621 | 0.033 / 0.425 | 0.633 |
| 100 | 77,504 | 0.009 / 0.237 | 0.394 | 522,526 | 0.154 / 0.675 | 1.137 |
| 1,000 | 192,000 | 0.020 / 0.398 | 0.580 | 466,796 | 0.210 / 0.599 | 1.047 |
| 7,000 | 1,344,000 | 0.096 / 1.727 | 2.083 | 1,715,000 | 1.152 / 3.115 | 4.598 |
| 10,000 | 1,920,000 | 0.140 / 2.456 | 2.851 | 2,225,886 | 1.600 / 4.485 | 6.464 |

Values are per-frame medians. At 10,000 trees, DNA took 2.85 ms wall time and PROC4 took 6.46 ms. The CSV includes 95th-percentile frame times, individual GPU stages and visibility counts.

[Full CSV](benchmarks/rx6750xt.csv) · [DNA and PROC4 images](benchmarks/comparison.jpg)

```bash
mkdir -p target/colibri-captures
cargo run --release --locked --manifest-path experiments/colibri-dna/Cargo.toml -- \
  --bench --size 1280x720 --frames 120 --warmup 24 \
  --csv target/colibri-captures/benchmark.csv --capture target/colibri-captures
```

This uses 120 measured frames after 24 warm-up frames per row on an AMD Radeon RX 6750 XT, Mesa RADV 26.2.5 and Ryzen 7 5700X. The offscreen test waits for each frame’s GPU submission and omits the overlay, display refresh and screenshot time. It uses the same scene rendering path as the window. All trees are within the overview at each preset. Shadows are off, LOD and textures are on, DNA starts at 8 × 16 for a close tree, and the budget setting is 2 million. Both use the same placements and viewpoint, with different LOD and splat coverage. PROC4’s advisory threshold can be exceeded, as its 10,000-tree row shows.

## Limits observed

- Fine branches and bark remain inspectable at close range. At low density, individual splats and seams can become visible. The far tiers keep the largest projected wood structure, so thin branches drop out and the forest has less coverage than PROC4.
- The demo uses one wood material and omits foliage. The DNA path uses the original normal map. The material submitted through PROC4’s public mesh API uses the original albedo and vertex normals.
- DNA shadows use the local map and camera-scheduled segments. Off-camera or distant trees can contribute incomplete shadows. The caps, shadow bias and splat footprint are approximations.
- The PROC4 reference supports its existing LOD and shadow settings. The culling, texture, normal and density controls change the DNA mode.
- The comparison is a standalone stress test of wood on a flat ground. Performance and memory for the full planetary scene require their own measurements.

```bash
cargo test --release --locked --manifest-path experiments/colibri-dna/Cargo.toml
```
