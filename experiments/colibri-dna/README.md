# Colibri DNA point-source experiment

The standalone window compares two sources for the original Colibri PROC4 point renderer. **PROC4** evaluates surface recipes built from the authored oak. **DNA** evaluates tapered cylinders from the converted oak. Press **Tab** to change the source while keeping the camera, placements, and render settings.

![DNA source selected in the standalone benchmark window](benchmarks/window.jpg)

## Run

From the repository root, use a Vulkan driver and an X11 or XWayland session. `COLIBRI_FONT` can override the default DejaVu Sans Mono overlay font.

```bash
cargo run --release --locked --manifest-path experiments/colibri-dna/Cargo.toml
```

The window opens in DNA mode on one tree. Use `-- --mode proc4` or `-- --mode dna --count 10000` to change the initial scene. `--tree DIR` selects the PTRE and PTUV pair. `--source GLB` selects the paired PROC4 geometry reference and the original bark albedo and color factor used by both sources. DNA reads reference bounds and material metadata from the GLB and uses the PTRE/PTUV data to evaluate all wood points.

| Control | Action |
| --- | --- |
| `Tab` | Switch between the PROC4 and DNA point sources |
| `1`–`5` | Select 1, 100, 1,000, 7,000 or 10,000 trees |
| `WASD`, `Q/E` | Fly forward, sideways or vertically |
| Right mouse drag or arrows | Look around |
| `Shift`, wheel | Move faster or dolly along the view |
| `F1`, `F2` | Overview or close bark inspection |
| `L`, `H` | Toggle common tree LOD or directional shadows |
| `,` / `.` | Change the common point budget preset (0.5–8 million) |
| `Esc` | Close |

## Verify the shared rendering path

1. `Forest::new` switches the model import between `add_point_mesh` and `add_point_cylinders`. Both use the same `PointRenderer`, placement code, and `prepare` and `draw` calls. They share the original camera, point budget, tree-level LOD, culling, near-density layers, and shadow settings. The demo supplies the same union bounds and nominal sample spacing to both planners. [Source selection and setup](src/baseline.rs) · [Shared frame](src/graphics.rs)
2. The CPU builds cylinder domain descriptors and virtual sample ranges. Each GPU lane retrieves its range and sequence index through the existing `local_sample` function, then evaluates the surface position and UVs from the indexed recipe or the analytic domain. DNA carries the derived normal alongside its descriptor address in the per-lane sample. The cylindrical shader defines functions only, with no entry point, storage writes, geometry draw, or sample-position buffer. [Domain descriptors](../../vendor/igor-renderer/src/cylinder_points.rs) · [Source decoding](../../vendor/igor-renderer/src/point_forest.wgsl#L232) · [Cylindrical evaluator](../../vendor/igor-renderer/src/point_cylinders.wgsl)
3. The original `fused_paint` projects the sample and reduces depth and owner with the same atomic key. The original texture lookup, mask, shading, shadow paint, `resolve` and `resolve_smooth` still run for both sources. The geometry path uses the original point footprint, with no triangle, quad or billboard generation. The original final screen composite presents the resolved pixels. The standalone ground and HUD are shared screen passes. [Original fused compute shader](../../vendor/igor-renderer/src/point_fused.wgsl) · [Shared shadow, shading and resolve](../../vendor/igor-renderer/src/point_forest.wgsl) · [Pipeline construction](../../vendor/igor-renderer/src/point_gpu.rs#L209)

`point_fused.wgsl` matched revision `b9339ce` byte for byte. Removing the three source-decoding guards in `recipe_word`, `recipe_normal`, and `local_sample` also reproduced that revision's `point_forest.wgsl` byte for byte.

## Matched-camera benchmark

[Render comparison](benchmarks/comparison.jpg) · [Overview CSV](benchmarks/rx6750xt.csv) · [Close-up CSV](benchmarks/close.csv) · [Shadow check CSV](benchmarks/shadows.csv)

| View | Selected samples per source | PROC4 GPU ms | DNA GPU ms | PROC4 / DNA GPU MiB |
| --- | ---: | ---: | ---: | ---: |
| 1 tree | 1,000,000 | 0.441 | 0.503 | 56.6 / 44.5 |
| 100 trees | 537,174 | 0.609 | 0.526 | 56.6 / 44.6 |
| 1,000 trees | 500,468 | 0.591 | 0.619 | 56.7 / 44.6 |
| 7,000 trees | 1,715,000 | 4.621 | 3.819 | 57.6 / 45.6 |
| 10,000 trees | 2,450,000 | 5.579 | 4.723 | 58.7 / 46.6 |
| Bark close-up | 1,000,000 | 0.462 | 0.488 | 56.6 / 44.6 |

The RX 6750 XT run used Mesa RADV 26.2.5 and a Ryzen 7 5700X, 1280 × 720, a one-million-site source template, and a four-million-site frame budget. Each mode used the same deterministic camera, placements, resolution, radius setting of 2 px, smooth resolve, tree LOD and culling. Shadows were off for the main runs. The harness checks visible tree counts, selected sample counts, footprint settings, and point budgets across both sources and fails on a mismatch. Selected samples count scheduled sites before GPU visibility tests. The CSV separates GPU compute (including on-demand geometry evaluation, culling, rasterization, and resolve) from ground and final composition. It records 120 measured frames after 24 warm-up frames for each main run, with completion of each offscreen submission before starting the next measurement.

The oak has 1,326 tapered segments. PTRE/PTUV occupy 79,584 bytes on disk. The CPU point-source data are 450,788 bytes for DNA and 13,293,428 bytes for PROC4, including runtime descriptors and virtual page metadata. Runtime descriptor bytes alone are 205,984 and 11,246,140 respectively. Allocated GPU memory in the CSV is the active `Igor` allocator usage plus the shared camera depth and timestamp readback. It includes the bark atlas, visibility and resolve resources and excludes the shared color target, HUD, allocator reserve, and CPU data. The conversion and source-size figures refer to wood only.

The one-tree images show similar silhouettes, with visible differences in bark UVs and branch junctions. The close-up resolves the cylindrical surface with the same footprint and budget as PROC4. The forest images retain differences in coverage and bark brightness from the evaluated geometry and normals. At very short camera distances or low budgets, the shared footprint can leave gaps. The original albedo, each source's UVs, and geometry normals feed the shared PROC4 shading. The sample uses one wood material and omits foliage and the GLB normal map. The experiment uses tree-level LOD because the optional PROC4 spatial repacker expects indexed-recipe headers. The current DNA descriptor address limits a template to 2,720 domains, including caps and junctions. The comparison profile is local to the standalone demo.

### Reproduce

```bash
CARGO_TARGET_DIR=target/colibri-dna cargo build --release --locked \
  --manifest-path experiments/colibri-dna/Cargo.toml
mkdir -p target/colibri-captures
target/colibri-dna/release/colibri-dna --bench --mode all --frames 120 --warmup 24 \
  --csv target/colibri-captures/overview.csv --capture target/colibri-captures/overview
target/colibri-dna/release/colibri-dna --bench --mode all --count 1 --detail \
  --frames 120 --warmup 24 --csv target/colibri-captures/detail.csv \
  --capture target/colibri-captures/detail
target/colibri-dna/release/colibri-dna --bench --mode all --count 1 --shadows \
  --size 1361x769 --frames 20 --warmup 8 --csv target/colibri-captures/shadows.csv
cargo test --release --locked --manifest-path experiments/colibri-dna/Cargo.toml
```

The first PROC4 run builds its recipe cache in `.igor-cache/colibri-dna-proc4`. The window reports the active source's preparation and GPU stage times alongside the selected sample count and point budget.

## Experimental native DNA (opt-in)

```bash
IGOR_DNA_NATIVE=1 IGOR_DNA_PIXEL_STEP=0.8 CARGO_TARGET_DIR=target/colibri-dna cargo run --release --locked --manifest-path experiments/colibri-dna/Cargo.toml
```

Tab still switches between PROC4 and DNA. Unset the flag for the previous matched-count source experiment. Native mode stores only descriptors and one AABB/address per analytic domain, in a single compatibility binding; the legacy virtual sample-range buffer is a dummy word. There is no precomputed density pyramid. Region/tree culling and the shared fused point reduction, shading and composite are retained. The demo forces radius zero and disables coverage expansion in both sources. Near domains are split into parameter patches and culled before GPU sampling. Far domains use one lane per domain. Sampling grids are computed from projected dimensions with a configurable pixel step (smaller means denser). Shadow grids use shadow-map scale. No geometry draws or intermediate point buffers are added.

The native overlay reports GPU-generated sites before per-point projection/depth rejection, and active analytic domains; it does not pretend these equal the legacy CPU selected-sample count. The old point-budget and LOD toggles do not set a native sample limit. A per-patch safety cap bounds the grid, but no global adaptive budget is implemented yet. Extreme near-plane crossings can still be undersampled; no watertight coverage is promised. The existing matched-count benchmark is intentionally disabled with the flag. This is an experimental path requiring local Vulkan/WGSL validation; the existing results above do not measure it.

### Continuous spline branches

Native DNA now defaults to smooth tubes. The original linear-cylinder source is
still available with `IGOR_DNA_SMOOTH_TUBES=0`. The loader reconstructs the
continuation chains already present in the exported asset, shares knot frames
and monotone radius derivatives, and evaluates cubic Hermite surfaces directly
in the GPU point generator. Authored endpoint UVs and angular repeats are
preserved, not replaced with random bark coordinates. No new mesh, sample buffer
or rasterizer is used. Side-branch root disks are removed. A side branch starts
at the parent's evaluated radius at its attachment parameter (projection onto
the authored parent chord), then tapers monotonically. If the authored branch
is oversized, its downstream radius profile is reduced proportionally; shared
knots are preserved and radius increases are clamped. No expanding collar is
used. The GPU evaluates a scalar monotone Hermite radius and a unit transported
frame, rather than interpolating radial vectors that can shrink during rotation.
True tips and the tree base retain their original caps. The existing rare
exposed-end junction sphere is retained.

This provides C1 continuity along a branch (in chord-length parameter, up to
frame quantization); overlapping side tubes are not an exact smooth Boolean
union and can still show a seam. The taper constraint changes the original
geometry where an authored branch was wider than its parent. The original circular-section
approximation, UV fit and missing normal map/foliage still limit fidelity.
Curved surface culling uses conservative cubic control hulls. The additional
geometry data is four floats per analytic domain in a shared descriptor tail,
independent of sampling density. Old benchmark results do not describe the
new geometry. No performance measurements were run for this change.

### Native fork joints (experimental)

With native smooth tubes, `IGOR_DNA_FORKS=1` is the default.
Set `IGOR_DNA_FORKS=0` to restore the previous monotone tubes.
Each side arm inherits the parent's evaluated center and ring plane at the
attachment, then bends toward its authored endpoint with a shorter start
tangent. Radius starts at the parent's radius and does not increase.
The native source adds a compact bidirectional span adjacency table and
uses a local implicit smooth-min junction envelope: exposed analytic
samples are displaced toward the shared rounded boundary and interior
samples are rejected. There are no extra geometry draws, triangles,
intermediate point buffers or changes to the common single-pixel rasterizer.
Authored UVs are retained per source arm; a seam can remain where UVs meet.

This is an approximate fork patch, not an exact watertight Boolean union:
ring-plane distance uses a short clamped solve, projection uses local
tangent-plane distances, and the influence is limited to the connected
parent and first child span. Very sharp or crowded forks and attachment
near a span boundary can still have holes or creases. The extra computation
is limited to spans with nearby fork links, but has not been timed.

### Bounded camera-adaptive sampling

Native camera density uses projected surface probes clipped against the near plane and viewport, rather than only the closest AABB depth. A clipped footprint bounds each grid (maximum 65,536 sites). Tiny domains retain a cheap estimate. Existing Hi-Z can reject complete patches. Base samples whose entire fork displacement sphere is outside the frustum skip the fork solve; wind fails open. The common single-pixel reduction is unchanged.

The camera pass reserves actual generated sites with a GPU atomic compare/exchange against the interactive budget. Zero selects 4 million; the hard safety ceiling is 16 million. Shadows are separate. The native seed pass is disabled to prioritize closer bands. Comma/period change the budget. Allocation within a band is opportunistic, not a fair screen-error allocator; exhausted budgets can omit surfaces. Probe density is approximate and can undersample. Aggressive backface rejection is not enabled because open ends and fork geometry can make it incorrect. No GPU validation or performance measurement has been done for this change.

### Ring-coherent native evaluation

Native smooth tubes share center, radius, frame, and derivatives across angular
samples. Near workgroups use up to 16 shared ring records; far lanes reuse a
ring in their inner loop. Angular samples are staggered. Expanded AABBs in
fork links reject unrelated spans before the nonlinear distance solve; whole
rings can skip junction evaluation. Unmoved samples use the existing exact
live pixel depth test before computing normals, rather than dropping all
back-facing geometry. Moved junction samples retain the conservative path.
No triangle, enlarged pixel, or intermediate point buffer is introduced.

`IGOR_DNA_RING_CACHE=0` selects the preceding camera sampling order and
per-site evaluator (tightened fork bounds still apply). Try
`IGOR_DNA_PIXEL_STEP=1.0` for denser coverage. The hard frame budget remains.
Neither the staggered grid nor depth rejection guarantees hole-free coverage.
The fork bounds exclude spurious long-distance influences of the approximate
ring-plane solver. This change has not been GPU-validated or timed.

### Inverse projection prototype (straight frusta)

```bash
IGOR_DNA_NATIVE=1 IGOR_DNA_INVERSE=1 IGOR_DNA_STRAIGHT=1 CARGO_TARGET_DIR=target/colibri-dna cargo run --release --locked --manifest-path experiments/colibri-dna/Cargo.toml
```

Smooth native DNA remains the default, with inherited branch bends and fork envelopes.
The inverse prototype is enabled only with both INVERSE and STRAIGHT explicitly set;
INVERSE alone does not alter the smooth tree or its forward renderer.

The inverse experiment deliberately uses right circular tapered cylinders,
not spline tubes or smooth fork fields. The demo converts endpoint ring
frames to the chord frame so the quadratic represents the actual test
surface. Spheres and planar end disks use analytic intersections as well.
Set `IGOR_DNA_INVERSE=0 IGOR_DNA_STRAIGHT=1` with native enabled for the
same geometry with forward sampling; unset both for the smooth fork path.

A clipped projected domain AABB bounds candidate pixels. Near workgroups
partition the rectangle into eight disjoint ranges; distant domains use
the existing lane scheduling. Each candidate evaluates the nearest valid
surface intersection, then feeds the existing depth/owner/color/normal
reduction directly at that pixel. No triangle geometry or point cloud is
created. Pixel-step no longer sets camera density in this mode. The shared
budget counts attempted pixel tests (including misses), not successful
surface hits. Rectangles can overlap and diagonal thin branches can cause
many misses; the budget may truncate coverage. This is a feasibility test,
not a claim of one test per final visible pixel. Wood is opaque. Wind or
unsupported domain kinds fall back to forward sampling; shadows remain
forward sampled. Smooth fork inverse solving is not implemented. No GPU
validation or timings have been performed for this change.

Restore the smooth forward renderer explicitly:

```bash
IGOR_DNA_NATIVE=1 IGOR_DNA_STRAIGHT=0 IGOR_DNA_INVERSE=0 IGOR_DNA_SMOOTH_TUBES=1 IGOR_DNA_FORKS=1 IGOR_DNA_PIXEL_STEP=0.8 CARGO_TARGET_DIR=target/colibri-dna cargo run --release --locked --manifest-path experiments/colibri-dna/Cargo.toml
```

### Baked fork coefficients (opt-in)

```bash
IGOR_DNA_NATIVE=1 IGOR_DNA_FORKS=1 IGOR_DNA_BAKED_FORKS=1 IGOR_DNA_PIXEL_STEP=0.8 CARGO_TARGET_DIR=target/colibri-dna cargo run --release --locked --manifest-path experiments/colibri-dna/Cargo.toml
```

At source creation, the existing smooth fork evaluator is reproduced on the
CPU. Each linked tube is divided into 4x8 parameter cells. Exposed cells
are fitted to a compact bilinear displacement and normal correction:
eight words per fitted cell, with quantized displacement and oct16 normals.
Identity cells use a bit only. Forty-nine validation samples per cell test
the quantized fit against a relative position tolerance of 0.1% of the
largest span radius and normal dot >= 0.999. Invalid, poorly fitted and
over-budget cells retain the original iterative solver; no sampled interior
cell is blindly removed. A 64 KiB per-model ceiling includes the index and
coefficients. The source log reports the number of fitted, identity and
reference cells and exact extra descriptor bytes. No point cloud or mesh is
stored. The ordinary smooth tube, UVs and single-pixel rasterizer are unchanged.

This is a bounded precomputation experiment, not yet a compression of the
entire model or a proof of global geometric error. Finite validation samples
can miss a narrow trim contour; cell boundaries may have small approximation
errors. Dynamic world transforms and wind still apply after local geometry
evaluation. Unset the flag (or set it to 0) to retain the exact previous
reference path. The CPU port and GPU path have not been compiled or timed.

### Fair native sampling budget

The native forward renderer now measures requested patch grids across all
camera jobs before painting. When total demand exceeds the hard budget,
each nonempty patch receives one sample (if the budget permits) and the
remaining budget is apportioned proportionally to requested sites; its 2-D
grid is reduced rather than abandoning whole spans when an earlier
workgroup wins an atomic reservation. Occlusion is disabled for the demand
estimate and remains enabled during paint. The hard cap and one-pixel
writes are unchanged. `IGOR_DNA_FAIR_BUDGET=0` restores the previous
first-come reservation scheme. The straight inverse experiment is unchanged.

This is not a guarantee of watertight pixel coverage: if the budget is
smaller than the number of patches, or projected density exceeds the
budget, samples can still be missing. Grid rounding and subsequent
occlusion can leave unused budget. The demand pass adds work and has not
yet been GPU-validated. The last two native statistic counters now store
requested sites and patch count instead of unused occlusion statistics
in the fair path.

### Compact native DNA pipeline (opt-in)

```bash
IGOR_DNA_NATIVE=1 IGOR_DNA_COMPACT=1 IGOR_DNA_FORKS=1 IGOR_DNA_BAKED_FORKS=1 IGOR_DNA_FAIR_BUDGET=1 IGOR_DNA_PIXEL_STEP=0.8 CARGO_TARGET_DIR=target/colibri-dna cargo run --release --locked --manifest-path experiments/colibri-dna/Cargo.toml
```

One atomic u64 per pixel stores exact depth, RGB565, and oct16 normal
from the same site. The fragment compositor reads it directly. No
full-size unpacked depth/owner/normal array, separate normal winner
buffer, resolve textures or fullscreen compute resolve. Four counters
and a small 4x4/16x16 Hi-Z hierarchy remain. Hi-Z reads packed depth
directly. Two 1x1 textures and a 4-byte shadow binding are layout dummies.
Compact mode disables shadows, instance hierarchy marks and fine Hi-Z
pixel refinement. AO remains optional; equal-depth ties no longer use
instance ID. The native geometry, sample density and host compositor
are otherwise retained. Not enabled for PROC4 or straight inverse.
Set IGOR_DNA_COMPACT=0 to restore the prior pipeline including shadows.
No compilation or GPU validation has been performed.

### Fast compact DNA (opt-in)

```bash
IGOR_DNA_NATIVE=1 IGOR_DNA_COMPACT=1 IGOR_DNA_FAST=1 IGOR_DNA_FORKS=1 IGOR_DNA_BAKED_FORKS=1 IGOR_DNA_FAIR_BUDGET=1 IGOR_DNA_PIXEL_STEP=0.8 CARGO_TARGET_DIR=target/colibri-dna cargo run --release --locked --manifest-path experiments/colibri-dna/Cargo.toml
```

* Precompute power-basis center and radius coefficients (48 bytes per
  domain, including unused zero records). Ring and camera probes evaluate
  them with Horner. Normalized quaternion frame and fork solver unchanged.
* Restrict angular sampling with a differential-based facing interval
  and silhouette slack. Fail open on linked rings, masked/moving surfaces,
  interior camera and near-plane intersections.
* Walk retained angular sites with a complex rotation recurrence,
  re-anchored every 16 lane steps. Small near grids and other primitives
  keep the original sampling path.
* Cache demanded grids and split dimensions in existing scratch
  (up to 2 MiB, fallback per job). Keep coarse Hi-Z and patch bounds,
  avoid the second set of projected probes. No stored points.

The overlay reports reserved lattice sites, not actual angular evaluations.
The freed angular budget is not redistributed yet. Set IGOR_DNA_FAST=0
for the previous compact path. No GPU validation or benchmarks performed.

### Temporal keyframe reuse (experimental)

Enable `IGOR_DNA_TEMPORAL=1` with compact native DNA and `IGOR_WIND=0`. The first frame renders normally. An unchanged camera reuses the full keyframe without geometry dispatches. Small movements reproject the last full keyframe directly using packed depth/color/normal and the current camera, then run the native surface pass with a reduced budget (`IGOR_DNA_TEMPORAL_REPAIR=0.08`, range 0–1). This is a sparse geometry repair, not an exact disocclusion-only solver. A larger camera change, scene change, resize, stopped camera after motion, or expired keyframe age forces a complete render. `IGOR_DNA_TEMPORAL_AGE=3` bounds the number of approximate frames between full renders (0 disables moving-frame reuse). The optional extra history costs 8 bytes per pixel. Reprojection assumes the previous pixel center and can leave holes or stale foreground on movement; no temporal image is used to create a new keyframe. The reference renderer remains available with TEMPORAL=0. No GPU validation or performance measurements yet.

### Native traversal safety guard

The sample cap does not bound domain traversal. The 5 key selects 10,000 instances, potentially millions of domains. Native DNA interactive shortcuts now refuse counts above 100 by default (including switching from PROC4 to DNA); the scene remains unchanged. A separate renderer preflight refuses frames whose scheduled near patch / far lane slots exceed 500,000, including CLI runs. The limits are experimental and not a guarantee against GPU hangs. Demand accumulation now reduces within each workgroup before updating the two global counters; geometry and temporal reuse are unchanged. Large forest support still requires hierarchical or instance-level LOD and bounded scheduling. The limits are controlled by IGOR_DNA_MAX_TREES and IGOR_DNA_MAX_TRAVERSAL; do not raise them until smaller tests are stable. No GPU validation performed.

### Recurrent motion (experimental, opt-in)

Enable IGOR_DNA_RECURRENT=1 together with TEMPORAL=1, COMPACT=1 and WIND=0. While moving, reproject the immediately previous image and update a rotating bounded subset of surface domains. IGOR_DNA_REPAIR_TRAVERSAL=8192 caps scheduled lane/patch slots (hard maximum 65536 and still subject to the normal traversal guard). IGOR_DNA_REPAIR_SITES=64000 caps reserved samples (hard maximum 250000, also bounded by TEMPORAL_REPAIR and the normal point budget). Skip Hi-Z rebuilds during approximate motion; depth competition remains atomic. The prior packed image is reused across scratch reallocations of equal viewport dimensions. There are no periodic full keyframes while moving. After the camera is stationary for IGOR_DNA_SETTLE_MS=120, render one complete frame, then reuse it. Scene/projection changes still rebuild. The moving image can have holes, stale foreground or accumulated reprojection drift, especially for fast zoom/rotation; the rotating domain subset is not a true disocclusion-only solver. The initial/stopped full frame still has the existing traversal guard and may be slow. No extra full-screen image beyond the existing temporal history. Set RECURRENT=0 for the prior keyframe mode. Compile and GPU performance not yet verified.

### Subpixel recurrent history

Recurrent temporal mode defaults to IGOR_DNA_SUBPIXEL=1. The existing 64-bit winner stores depth24 (truncated f32), 12 fractional XY bits, oct12 normals, and RGB565. All three stages agree on the packing. Reprojection reconstructs the fractional sample position and uses unbiased stochastic rounding to reduce sticking from very small camera changes. A normal-based test rejects some newly backfacing samples. This is not exact visibility tracking, and depth/normal precision is slightly reduced. No new buffers. IGOR_DNA_SUBPIXEL=0 restores the previous recurrent format. No GPU validation performed.

### Masked recurrent repair

IGOR_DNA_MASK_REPAIR=1 (default for recurrent mode) reuses the 4x4/16x16 Hi-Z scratch during motion. After reprojection, one compute group per 16x16 tile classifies unknown pixels and mixed/depth-discontinuous cells. A coarse depth bound skips safely hidden domains and patches before sampling; the fine dirty mask provides per-pixel replacement hysteresis. New nearer surfaces may still replace clean pixels. Empty background is not certified empty, so this is not an exact visibility oracle. The existing rotating CPU repair subset and traversal/sample caps remain; no extra full-screen allocation or separate geometry solver. Deterministic subpixel rounding replaces stochastic rounding in masked mode (very small steps can still quantize away). Presentation bridges a one-pixel gap only between depth/normal-compatible opposite samples; those approximate pixels are never fed into history. The first/stopped complete frame retains the original evaluator and no mask or gap bridging. Set IGOR_DNA_MASK_REPAIR=0 for the previous recurrent mode. No compilation or GPU validation performed.

### Anchored masked reprojection

IGOR_DNA_ANCHOR=1 (default in recurrent mode) keeps the last full history immutable. Each moving frame projects directly from that pose, not from an already resampled image. This prevents cumulative loss of source samples through screen-space collisions, offscreen rejection and repeated quantization. Fresh sparse repair is applied to the displayed frame but not written back to the anchor. Full refreshes occur when camera displacement exceeds 15% of nearest visible bound depth (clamped to 0.12–4 world units) or orientation changes by 10 degrees, subject to a 100 ms minimum anchor interval. Scene/projection changes and the existing stationary settle also refresh. Tune with IGOR_DNA_ANCHOR_SHIFT, IGOR_DNA_ANCHOR_ANGLE, IGOR_DNA_ANCHOR_MIN_MS. IGOR_DNA_ANCHOR=0 restores recursive history. No new memory, all traversal and sample safety limits retained. Large camera moves still require an expensive full render and may leave holes before the refresh; masked repair is not yet a full disocclusion solver. Compilation/GPU validation pending.

### Compiled rational surface (opt-in)

Enable IGOR_DNA_SURFACE=1 with native compact DNA, FAST=1 and RING_CACHE=1. Bake the exact quadratic numerator and denominator of the normalized quaternion interpolation for each smooth tube. A 96-byte record per domain contains the cosine/sine basis coefficients, not surface samples. The loader compares basis values and derivatives against the existing evaluator at 17 parameter values; non-finite or inaccurate records fall back. The cubic center and radius use the existing FAST power basis. The resulting factorized rational surface is C(t)+A(t) cos(theta)+B(t) sin(theta), where A and B combine the scalar radius and orientation. Ring preparation also shares scaled axial derivatives and transforms the three coefficients to homogeneous camera space once per ring; angular sites require a linear combination and perspective division, not a per-site quaternion rotation and full camera transform. The exact existing fork path is retained for linked rings; nonlinear wind falls back to the original projection. Non-ring primitives and small grids that bypass the ring cache retain the original evaluator. No extra point cloud or screen buffer. Original point budget, masks, and traversal guards remain. This is a first compiled surface path, not a direct inverse pixel solver or tile-owned renderer. Additional descriptor memory and GPU speed must be measured. Set IGOR_DNA_SURFACE=0 for reference. Compile/GPU validation pending.

### Differential inverse surface (experimental)

IGOR_DNA_DIFFERENTIAL=1 with IGOR_DNA_SURFACE=1 enables local screen-space inversion of smooth opaque near-band tube spans. A reserved UV lattice is partitioned into 12x12-site cells. Each cell computes the analytic projected Jacobian at its center and checks eight boundary probes for curvature, facing and determinant changes. Suitable cells enumerate pixel centers in a bounded projected rectangle, predict UV from the previous successful pixel on a scanline (or the center seed), and perform at most two Newton corrections. Only converged roots (<=0.15 pixel reprojection error) are written to the existing packed depth/normal/color winner. The nearest domain depth permits an early skip before solving when an existing winner is provably in front. Unsuitable cells use the existing smooth ring evaluation; fork-influenced spans, cutout materials, wind, near-plane crossings, far bands and small lattices keep the reference path. No persistent UV/ID buffer or inter-frame UV transport yet: this isolates spatial continuation and the inverse solver. The existing masked temporal mode remains compatible but is not needed for the initial experiment. Candidate count is bounded by the existing reserved grid count, though each candidate can evaluate the surface multiple times; reported generated sites remain reservation counts, not actual Newton evaluations. Boundary probe checks are heuristic and may miss folds or leave coverage gaps. No extra point cloud or GPU buffer. Performance and coverage require device validation. Disable with IGOR_DNA_DIFFERENTIAL=0.

### Temporal UV continuation (single-tree experiment)

Enable IGOR_DNA_UV_REPAIR=1 with native compact SURFACE, TEMPORAL, RECURRENT, SUBPIXEL, ANCHOR and MASK_REPAIR. The anchor winner allocation and its history each append an 8-byte-per-pixel metadata plane: depth rank24, descriptor16, U12, V12. No additional storage binding. During full geometry rendering a separate atomic reduction records a UV candidate; the independent color and metadata reductions are checked for matching depth and validated again by evaluating the actual UV projection. Reprojection transports the metadata plane along with the color winner. A new 8x8 compute pass uses the existing dirty mask and nearby real UV seeds (up to 8 screen pixels in each coordinate); each missing pixel is solved with a Jacobian predictor and at most two Newton corrections. It accepts only front-facing, well-conditioned roots within 0.15 pixel, bounded UV displacement, compatible seed depth and source location, and rejects fork-influenced continuations. Existing depth reduction and normal sparse repair remain. A maximum half of the existing repair budget is charged at four sites per attempted solve; no unbounded geometry loops or additional traversal. The mode is restricted to one placed instance to avoid model/instance descriptor aliasing. Both appended planes cost 16 bytes per viewport pixel in total, included in allocation budget; the HUD may report the previous estimate. Metadata is not an exact atomic pair with RGB; validation rejects most mismatches but equal-depth ambiguity remains. Only holes near reprojected seeds can be repaired, not newly revealed surfaces with no seed or fork regions. No persistent Jacobian cache yet. No compilation/GPU validation performed. Disable with IGOR_DNA_UV_REPAIR=0.

Temporal UV repair v2: restrict inverse continuation to gaps bracketed by matching descriptor seeds along a horizontal, vertical or diagonal line (1/2/4/8/16 pixel offsets). Interpolate the wrapped UV, solve at the real pixel center and verify depth, facing, and fork clearance. This intentionally does not extrapolate into background or recover a surface with no matching seeds. A workgroup shares one bounded CAS reservation for its candidate roots, charging at most one quarter of the total repair budget. The remaining budget is available to the existing DNA pass. These changes do not eliminate all disocclusions. GPU compilation/performance not validated.

### Layered temporal anchor (opt-in)

IGOR_DNA_LAYERS=1 with native compact TEMPORAL, RECURRENT, SUBPIXEL and ANCHOR enables two coherent RGB/normal/depth/subpixel winner layers at complete anchor creation. The second layer replaces the experimental UV plane (UV_REPAIR is mutually exclusive). First render the front, then replay the same curved geometry jobs with front Hi-Z disabled; only candidates behind the fixed front by a depth separation and with a front-facing normal are eligible for the hidden layer. The nearest eligible hidden candidate wins an independent atomic u64 reduction. This is a sampled depth peel, not an exact distinct-object layer: grazing surfaces and undersampling may still interfere. No upper separation is imposed, so distant occluded trunks can contribute. IGOR_DNA_HIDDEN_PERCENT defaults to 25 (5–40, max 1M reserved sites); the front gets the remaining budget. The combined reservation counter cannot exceed the original native sample cap. If doubling the geometry traversal exceeds the existing safety limit, omit the peel for that anchor. During camera motion both immutable layers are reprojected into the single visible winner, then existing mask repair runs. Full geometry is not peeled during motion or unchanged frames. IGOR_DNA_GUARD_PX defaults to 16 (0–32), extending the allocated render/reprojection rectangle on all sides while presentation crops to the real viewport. This uses actual offscreen samples, not enlarged point splats. Both hidden planes cost 16 bytes per padded pixel across current/history, approximately 33.1 MiB at 1920x1080 with a 16px guard, plus padding overhead for front planes and hierarchy. Guard, second layer and periodic full anchors do not guarantee all disocclusions. No compilation or GPU validation performed. Disable with IGOR_DNA_LAYERS=0.

### Inverse image warp (experimental)

IGOR_DNA_IMAGE_WARP=1 with LAYERS=1 enables an image-only gather pass during motion. The existing reproject pass writes to the second current plane as an immutable screen-space seed map, rather than the visible output. The hidden history plane remains intact; anchored motion never copies this scratch back to history. IGOR_DNA_IMAGE_STRIDE=1 (default) transfers all real samples; 2 transfers at most one nearest sample per 2x2 source block per layer. The gather owns each destination pixel, copies existing seeds and fills missing pixels in nonempty 8x8 tiles using at most two nearby seed tangent planes. It maps the destination ray backward into both anchor layers, checks stored depth/normal and actual sample position, and writes the nearest accepted result without a global depth competition in the gather. These are local projective tangent-plane approximations, not a cached per-tile homography or exact visibility solver. No geometry calls or new allocation in the gather; existing bounded DNA repair still runs afterwards. Entire empty tiles, discontinuities, grazing surfaces and newly revealed unsampled geometry can remain missing. Stride 2 may lose thin features or cause more holes; compare stride 1 and 2 at the same camera path. One extra GPU pass and full-screen traffic may outweigh scatter savings. The stationary path is unchanged. No compilation or GPU validation performed. Disable with IGOR_DNA_IMAGE_WARP=0.

### IMAGE_ONLY benchmark (separate early-return path)

Enable IGOR_DNA_IMAGE_ONLY=1 with NATIVE, COMPACT, LAYERS, TEMPORAL, RECURRENT, SUBPIXEL and ANCHOR, and WIND=0. The very first compatible complete anchor is generated by the normal bounded DNA renderer. Thereafter prepare() exits before candidate construction, placement traversal, LOD selection, full scene hashing, job preparation, repair masks and geometry dispatch. Moving frames only clear current screen buffers, reproject the two immutable anchor layers, optionally execute the image gather, and present. No periodic angle/translation refresh and no DNA repair during continuous motion. The geometry counters and sample budget are zero, while the displayed tree/LOD count is from the anchor. IGOR_DNA_IMAGE_WARP=0 measures pure full-resolution layered scatter; =1 adds the existing inverse gather (IMAGE_STRIDE=1 or 2). IMAGE_GAP=0 (default) disables the old display-only crack bridge; =1 optionally enables it. A stopped camera waits SETTLE_MS then builds one complete anchor. Static exact frames also skip tree traversal. Resolution, projection, near plane, region identity/storage/count/rebase and budget/LOD/step changes invalidate history. The inexpensive signature visits region metadata, not individual trees; in-place mutation of a placement in a static region with unchanged storage/count is unsupported in this benchmark. Anchor creation retains the existing max traversal/sample safeguards; hidden peel may be skipped when its extra traversal is unsafe. Large motion will expose holes or leave the cached field of view because no geometry is generated in that interval. No incremental anchor updates in this experiment. No compilation/GPU validation performed.

### DNA SCREEN: exclusive pixels, CPU adaptive BVH tile lists

Set IGOR_DNA_SCREEN=1 IGOR_DNA_NATIVE=1 IGOR_DNA_COMPACT=1 IGOR_DNA_TEMPORAL=0 IGOR_WIND=0. The mode uses one immutable model-space BVH from the existing conservative native domain AABBs (no surface samples). CPU placement culling uses 8-instance chunks on Bevy workers. Independent parallel model traversals project node bounds conservatively, split big projected nodes, and submit smaller nodes/subtrees to 8x8 tiles. CPU sorts tiles in parallel by conservative nearest depth. IGOR_DNA_SCREEN_CUT_PX defaults to 32 (8–128). GPU visits only tile-listed subtrees, traverses their static AABBs, and solves original analytic surfaces using chord seeds and bounded inverse refinement; the original joined-fork evaluator and material/alpha ABI are retained. The solver is numerical, not a guarantee of every root. One invocation owns each pixel, stores local nearest hit in registers and writes once (including zero for misses). No geometry samples, winner atomics, winner clear, temporal, repairs or hidden layers. The existing compact presentation pass remains for lighting and depth compositing. Existing native source/compact renderer resources remain allocated for the experimental integration; the new shared BVH/recipe buffers and persistent tile list are additional. Screen counters report tile refs and conservative worst-case node visits; generated sites is zero (not the number of ray tests). Guard SCREEN_MAX_REFS (default 1M, hard cap 2M) and SCREEN_MAX_WORK (default 80M, hard cap 160M) reject a frame instead of dropping candidates. No wind or shadow maps. Static checks only; Rust compilation and GPU validation still needed.

### DNA SCREEN packet traversal (default)
`IGOR_DNA_SCREEN_PACKET=1` (0 selects the independent-lane reference on the same lists). Each CPU tile entry now stores a conservative 64-bit pixel rectangle mask. Camera-space projection bases are computed once per placement. The default `IGOR_DNA_SCREEN_CUT_PX=8` and `IGOR_DNA_SCREEN_SUBTREE=15` (1–63 nodes) cap the size of submitted subtrees. The preflight counts only possible pixel lanes plus one group visit per node; existing hard caps are unchanged. GPU lanes advance together through the ordered references and through each subtree. Lane zero loads shared metadata; row-local workgroup votes skip entire subtrees when no active lane can hit. A lane is final only if its accepted hit is no farther than the next conservative depth lower bound, not merely after a first hit. The group skips references with no remaining covered lanes and terminates if all lanes are final. Shared bit operations/votes use workgroup atomics only, never global pixel-buffer atomics. Edge lanes participate in every barrier. Every valid output pixel is written once. The existing analytic root evaluator is unchanged; exact per-pixel roots and shading remain lane-local. No CPU opaque-coverage occlusion inference, no additional global image planes. The preflight may still reject large views; no workload-limit increase. Static tests for masks added; compilation and GPU validation required.
