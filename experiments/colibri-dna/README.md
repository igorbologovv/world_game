# Colibri DNA tree demo

The standalone Vulkan window compares **PROC4**, **DNA-HW** hardware splats and **DNA-C** compute splats on the same wood-only Hero Oak asset. Press **Tab** to cycle through them with the camera and tree positions held in place.

![DNA-C window with live segment, sample, and timing stats](benchmarks/compute-window.jpg)

## Run

From the repository root, use a Vulkan driver and an X11 or XWayland session. DNA-C requires 64-bit shader atomics and an RGBA8 or BGRA8 presentation surface with copy support. The window uses DNA-HW if those features are unavailable. The overlay finds DejaVu Sans Mono in standard Arch and Debian locations. Set `COLIBRI_FONT` to use another TTF file.

```bash
cargo run --release --locked --manifest-path experiments/colibri-dna/Cargo.toml
```

The window opens in DNA-C on one tree. Use `-- --mode proc4`, `-- --mode dna-hw` or `-- --mode dna-compute --count 10000` to select the initial mode and scene. The old `dna` option still selects DNA-HW. `--tree DIR` loads another pair of PTRE/PTUV files. `--source GLB` supplies the wood reference and `--bark DIR` supplies `albedo.png` and `normal.png`.

| Control | Action |
| --- | --- |
| `1`–`5` | 1, 100, 1,000, 7,000 or 10,000 trees, with the corresponding overview |
| `Tab` | PROC4 → DNA-HW → DNA-C |
| `WASD`, `Q/E` | Fly forward, sideways or vertically |
| Right mouse drag or arrows | Look around |
| `Shift`, wheel | Move faster or dolly along the view |
| `F1`, `F2` | Overview or close bark inspection |
| `L`, `H` | LOD and directional shadows |
| `C`, `T`, `R` | DNA frustum culling, bark textures and normal-map shading |
| `-` / `=`, `[` / `]` | DNA axial and circumferential sampling. In DNA-C these are floors for close trees. |
| `,` / `.` | Point budget preset from 0.5 to 8 million |
| `B`, `P` | DNA skeleton or fixed-size point view |
| `Esc` | Close |

## Rendering paths

The CPU shares the same PTRE/PTUV loader, quantized joint frames, segment ranking and placement planner between the two DNA modes. The tree input is 79,584 bytes and the GPU template is 106,160 bytes, including the derived junction sphere. CPU frustum culling selects trees and reserves floor samples within the budget. The DNA shaders share the parametric surface, UV, normal-map shading and segment culling functions.

- **DNA-C** first computes a sampling grid for each visible segment from its projected axial length and projected circumference. The target spacing is 1.12 px. Available budget above the floor is split in proportion to each segment’s extra demand. A close trunk can use a finer grid than a distant tree because owner IDs assign the spare bits to site indices. The raster kernels evaluate positions directly from segments, project them and test round footprints between 0.86 and 1.55 px in radius. An atomic max packs reverse-Z depth and owner into each pixel’s 64-bit winner, following Colibri’s fused visibility reduction. The owner identifies a segment job and sample index. Color resolve re-evaluates the winning sample’s normal and UV, shades it, and writes the packed output color. It also shades the flat ground and blends the window HUD. Presentation is a buffer-to-texture copy. Shadow rendering uses a separate compute sun-depth buffer. The mode submits zero graphics draws and uses no point-position buffer. [Compute shader](src/dna_compute.wgsl) · [Compute passes](src/compute.rs)
- **DNA-HW** retains the original density and rasterization. The vertex shader generates two triangles per sample, and the fragment shader masks each quad to a tangent-oriented disk. Its footprint follows the gap between samples, which can create elongated patches at low axial density. [Hardware shader](src/dna.wgsl)
- **PROC4** uses the existing public `igor_renderer::PointRenderer` with the original GLB’s wood triangles, vertex normals, albedo and UVs. The demo undoes the GLB normalization in the placement transforms. PROC4’s recipe scheduling, Hi-Z buffers and resolve are tied to its internal input format. DNA-C adopts its fused pixel winner and resolve approach with a segment/sample owner and shares the demo’s camera and timing infrastructure. The reference recipe cache is under `.igor-cache/colibri-dna-proc4`. [PROC4 reference setup](src/baseline.rs) · [Colibri fused rasterizer](../../vendor/igor-renderer/src/point_fused.wgsl)

The overlay shows FPS, CPU preparation, GPU stages, tree and GPU-accepted segment counts, sample sites, current budget and memory. DNA-C separates GPU scheduling, shadow, sample generation with rasterization, and color resolve with the final copy. PROC4’s reported samples are selected recipe samples before internal GPU rejection. Both DNA modes count scheduled surface sites before per-site clipping.

## Matched-camera benchmark

[Render comparison](benchmarks/compute-comparison.jpg) · [Overview CSV](benchmarks/compute-overview.csv) · [Close-up CSV](benchmarks/compute-close.csv) · [Silhouette measurements](benchmarks/compute-coverage.csv)

| View | PROC4 GPU / wall ms | DNA-HW GPU / wall ms | DNA-C GPU / wall ms |
| --- | ---: | ---: | ---: |
| 1 trees | 0.40 / 0.60 | 0.38 / 0.53 | 0.36 / 0.49 |
| 100 trees | 0.58 / 0.96 | 2.04 / 2.20 | 0.47 / 0.60 |
| 1,000 trees | 0.53 / 0.96 | 10.39 / 10.59 | 1.97 / 2.12 |
| 7,000 trees | 1.74 / 3.17 | 10.47 / 10.81 | 1.52 / 1.74 |
| 10,000 trees | 1.76 / 3.60 | 10.60 / 10.98 | 1.46 / 1.81 |
| Bark close-up | 0.35 / 0.54 | 0.15 / 0.32 | 6.33 / 6.49 |

| View | PROC4 selected | DNA-HW sites | DNA-C sites | PROC4 / DNA-HW / DNA-C MiB |
| --- | ---: | ---: | ---: | ---: |
| 1 trees | 265,621 | 169,856 | 266,417 | 56.5 / 31.4 / 12.3 |
| 100 trees | 522,526 | 1,592,400 | 1,717,884 | 56.5 / 31.4 / 16.3 |
| 1,000 trees | 466,796 | 7,992,000 | 7,995,420 | 56.7 / 31.4 / 28.3 |
| 7,000 trees | 434,000 | 7,980,000 | 7,980,990 | 57.4 / 31.4 / 28.3 |
| 10,000 trees | 410,000 | 7,920,000 | 7,920,000 | 58.5 / 31.4 / 28.3 |
| Bark close-up | 305,393 | 1,120 | 1,780,689 | 56.5 / 31.4 / 12.3 |

The tables show per-frame medians. At 10,000 trees, DNA-C spent 0.039 ms scheduling, 1.362 ms sampling and splatting, and 0.049 ms resolving and copying color. Its foreground covered 78,114 pixels, compared with 71,333 for DNA-HW and 94,543 for PROC4. DNA-C’s 10,000-tree silhouette IoU was 91% with DNA-HW and 63% with PROC4.

At the 2 × 16 bark close-up, DNA-C reached 97% silhouette IoU with DNA-HW and 89% with PROC4. It generated 1.78 million sites to fill the trunk with bounded footprints and took 6.33 ms GPU time. The hardware mode shaded 1,120 sites using much larger tangent-aligned patches. This close-up is the expensive case for adaptive sampling.

Each case uses identical object placements, camera and 1280 × 720 output across modes. Shadows are off. Each row has 120 measured frames after 24 warm-up frames on an RX 6750 XT with Mesa RADV 26.2.5 and a Ryzen 7 5700X. The offscreen test waits for every submission, without display refresh, HUD or screenshot overhead in the reported times.

For silhouette matching, the single-tree overview uses the default DNA 8 × 16 grid floor and a 2 million DNA budget. The close-up uses a 2 × 16 floor. The forest overviews keep higher DNA segment detail through the same 2 × 6 floor with LOD reductions off, a 2 million budget for 100 trees and an 8 million budget from 1,000 trees up. DNA-C still adapts its grid. PROC4 uses spatial LOD and the fused path, one million recipe points per template, and a one-pixel splat with smoothing disabled. For 7,000 and 10,000 trees it uses zero added splat radius and far/horizon strides of 4 and 6 respectively. This reduces the wide-view coverage gap while keeping the reference shader and LOD pipeline in use.

Coverage measures how many pixels differ by more than 12 values in any 8-bit RGB channel from the matching ground-only image. Intersection over union (IoU) measures agreement between the foreground masks. This matches visible coverage approximately. It leaves differences in twig visibility, texture filtering, depth and the way points fill the silhouette. [Coverage script](benchmarks/coverage.py)

### Memory accounting

GPU bytes include the active backend’s template, textures, scheduling, visibility and output staging buffers, plus its depth resources and readback. DNA figures sum the resource sizes requested by the demo. PROC4 uses the native allocator’s live allocations labelled `Igor` plus camera depth and readback. They exclude the common presentation target, the UI texture, inactive mode allocations, allocator reserve and CPU memory. DNA-HW retains its 16 MiB sun texture even with shadows off. DNA-C allocates its sun buffer when shadows are enabled. DNA-C’s reusable segment-work buffer grows with candidate count and its per-pixel buffers scale with resolution.

### Reproduce

```bash
CARGO_TARGET_DIR=target/colibri-dna cargo build --release --locked \
  --manifest-path experiments/colibri-dna/Cargo.toml
bash experiments/colibri-dna/benchmarks/run-compute.sh \
  target/colibri-dna/release/colibri-dna target/colibri-captures
python experiments/colibri-dna/benchmarks/coverage.py target/colibri-captures \
  > target/colibri-captures/coverage.csv
```

The coverage script requires NumPy and Pillow. Use the binary’s `--bench --mode all` for a quick run with the interactive defaults. `--capture` also saves a ground-only reference for each camera. The [earlier two-mode measurements](benchmarks/rx6750xt.csv) used different forest coverage settings.

### Limits

- The hard budget and per-segment limits can leave gaps if the camera gets very close or a dense scene uses a small budget. The footprint stays round and bounded under that pressure.
- Compute splats use center depth with nearest-winner visibility. Point sampling and depth ties can expose minor differences at fork seams and twig edges. The caps and local sun map use sampled approximations. The sun map uses the camera-scheduled segments.
- The demo uses one wood material and omits foliage. The DNA modes use the original normal map. The material submitted through PROC4’s public mesh API uses albedo and vertex normals.
- This is a standalone stress test on flat ground. The planet scene and its lighting, terrain, and forest systems have their own workload.

```bash
cargo test --release --locked --manifest-path experiments/colibri-dna/Cargo.toml
```
