# Planetary PROC4 tree library experiment

The default point-forest path uses the upstream PROC4 shared recipe builder,
thresholded texture alpha masks, and RGB565 owner color. The host retains its
planetary quaternion transforms, floating origin, camera projection/jitter,
reverse-Z depth composition, chunk streaming and existing Hi-Z traversal.
Directional IDX/seed traversal was subsequently added (see below).

Each original or authored library model gets a single shared descriptor table
(256 palette entries followed by recipes), referenced by all its LODs and pages.
Tables are per model to stay within storage binding limits as the catalog grows.
The source is sampled on the GPU; no dense per-model point binaries are created
in PROC4. Compact recipe and virtual page files are now cached (see below). The 60 authored GLBs contain independently generated skeletons, so this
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

## IDX4 and denser LOD experiment
Default PROC4 now has half-count LODs (rather than quarter-count), with matching
spacing thresholds and a larger procedural page cap. IDX4 is enabled by default;
use IGOR_SUPERSORTED_BLOCKS=0 for a matched baseline. The conservative directional
lookup operates in each tree's quaternion-transformed local frame. Pages below
64 blocks bypass indexing. IGOR_SEED_ON_BLOCKS and IGOR_SEED_OFF_BLOCKS default
to 500000 and 350000. IGOR_SHADOW_INDEX=0 disables sun-space index selection.
Seed blocks are rendered first and included in the owner pass. Candidate ranges
are conservatively widened, never assumed opaque. Whole streamed-region bounds
are checked before expanding trees; grouped forest proxy LODs are not yet added.
F8 lists exact LOD histogram, camera/shadow candidate blocks, seed blocks,
scheduled groups, dispatches, selected virtual samples and CPU planning time.
IGOR_GPU_PROFILE=1 enables Bevy render diagnostic logging for clear, seed,
individual depth and Hi-Z bands, shadows, owner, resolve and host composite.
GPU measurements are available only when supported by the host device; the CPU
plan time is not GPU time. Compare stationary same-camera runs with shadows on,
identical point counts, pixel step and resolution. No performance gain asserted
until measured. Run cargo check and vendor tests before GPU validation.

## Opaque shadow receiver
The point forest now executes after host opaque geometry and before transparency.
The camera depth texture is sampleable. The receiver reconstructs the local point
frame from reverse-Z depth and the inverse jittered camera matrix, then samples
the existing two point shadow cascades. It darkens opaque color before the forest
is composited with depth, so trees keep their own lighting and are not darkened
twice. This is a screen-space opaque receiver, not native Bevy directional-light
shadow integration; transparent water is not a receiver. It also affects opaque
meshes and attenuates their combined lighting approximately. IGOR_GROUND_SHADOWS=0
provides a matched baseline; IGOR_GROUND_SHADOW_STRENGTH defaults to 0.65.
The GPU diagnostic label is igor_ground_shadows. Verify with a fixed sun/camera,
shadows on/off, MSAA on/off, terrain contact, and floating origin crossing.

## Parallel CPU planner
Uses the already initialized Bevy ComputeTaskPool by default, without a new
pool or a mode switch. Large streamed regions are split into 256-tree slices;
scoped worker tasks collect candidates in private vectors. Results are restored
in input order, sorted by distance and assigned the unchanged reference budget
and owner IDs. A second scoped stage builds IDX4 camera and shadow jobs in
private maps, followed by deterministic merge and existing dispatch batching.
Small workloads or use outside an initialized Bevy app run inline. F8 now
reports pool size, culling/sort time, IDX/job planning time (including serial
budget), and merge/batch time. The pool size is configured by Bevy, not Igor.
No WGSL, quality, LOD, shadow or budget changes are intended. Test the scope
ordering unit test and compare identical-camera counts and frame times.

## Hard camera sample budget
IGOR_POINT_BUDGET (default 20000000; 0 disables the limit) now caps the sum
of the full selected camera LOD sample counts before IDX and GPU culling.
No per-block stride approximation is used. First reserve coarsest LODs in
near-to-far order. Allocate the remaining budget proportionally to desired
sample counts above those floors, with weights 4/2/1 for near (<16 m), mid
(<48 m) and other trees. Redistribute unused capacity in near-to-far rounds
of single LOD upgrades. All visible trees are retained when their minimum
coverage fits; otherwise omitted trees are counted explicitly. This can
change visual density and may introduce LOD transitions under load. Shadow
cascades retain their independent original LOD selection; their full sample
counts appear separately. The cap is per camera pass, not an aggregate GPU
operation count across depth/owner/shadows or a guarantee of frame time.
Adaptive seed uses the actual allocated block workload. F8 reports requested
samples, selected/budget, minimum coverage, degraded/omitted trees and shadow
samples. Run the point_budget tests and compare fixed-camera screenshots
with IGOR_POINT_BUDGET=0, 20000000 and 40000000.

## Stable budget LOD and adaptive coverage
A stable placement key uses centimeter-quantized planetary-space tree center
and model ID, independent of floating origin and frame-local sorting. A finer
LOD must be requested for six consecutive frames before changing; a necessary
coarsening is immediate to honor the hard cap, but a one-step previous finer
LOD is retained when spare budget permits. History expires after 120 frames
and is not reused after a visibility gap. This is hysteresis, not temporal
reprojection or cross-fading. F8 reports changes and held transitions.
Each selected tree uploads world-space sample spacing (base spacing scaled by
sqrt(base count / LOD count) and instance scale). Resolve projects that spacing
at each measured sample depth and uses a bounded circular radius (0.85 times
projected spacing, at least IGOR_SPLAT_RADIUS and at most IGOR_ADAPTIVE_SPLAT_MAX,
default 3 pixels). Both resolve paths use the same rule, and Hi-Z expands its
occlusion test by the maximum radius. No synthetic centers feed the depth/owner
passes. The shared tile caches the radius to avoid repeated storage lookups.
No extra point budget, geometry or shadow changes. Compare stationary and
moving cameras, 60M budget, adaptive max 1 vs 3; larger footprints can blur fine
silhouettes or increase resolve cost. Unit tests cover alternating requests and
sudden pressure. Visual stability and performance require GPU testing.

## Persistent PROC4 model cache
All original and library models use the same persistent cache path in PROC4.
On first use, shared recipes, palette, LOD spacing, virtual pages and block
bounds are generated and saved to .igor-cache/planet-proc4/proc4-v1-nCOUNT/
(one .igp4 file per model). IGOR_POINT_CACHE_DIR can override the base directory.
A cache key includes normalized geometry, texture pixels/material indices,
source builder versions, target architecture/endianness, model ID, density
and page limits. Different densities can coexist. Frame point budget and
camera settings do not affect the cache. Temporary files are synced and then
renamed, and payloads are validated with bounded lengths, descriptor and
segment checks, LOD counts and a checksum. Invalid files are rebuilt; disk
errors fall back to in-memory generation instead of disabling point rendering.
The cache does not contain billions of expanded samples. Source GLBs/stock
meshes and material atlas still load so model IDs/materials remain valid;
IDX4 is still built from cached block bounds on GPU initialization, and alpha
masks are rebuilt. GPU resources must be uploaded on every process start.
This change targets startup time, not FPS. The existing gitignore excludes
.igor-cache. Test cold and warm starts with identical model densities; expect
one 'Igor PROC4 cache saved' per newly built model and 'cache hit' on next run.
A unit test compares every serialized page and descriptor against its source
and rejects wrong density, corrupt checksum and truncation.

## Material-aware irregular splats
PROC4 defaults to stable irregular masks for enlarged adaptive splats; set
IGOR_SPLAT_MASKS=0 to compare the original circles. Four dense 5x5 foliage
masks are rotated in quarter-turns. Wood uses tapered elongated footprints
oriented by the tree's projected up vector, with deterministic oblique
variation. Alpha-cutoff and green-color proxies distinguish foliage from
wood; this is not exact branch/trunk segmentation. Small near-field splats
retain the circular footprint. A stable planetary placement hash and the
recipe sample sequence select the shape; no screen position or frame number
is used as a seed. Five low bits of the positive camera-depth key store the
shape, preserving RGB565 and the existing buffer layout. Depth and owner
use the identical packed key; all camera-depth reconstruction strips the
metadata. This quantizes depth to 32 adjacent float values; Hi-Z's existing
relative safety margin exceeds that quantization. Shadow depth is unchanged.
Both resolve paths use the same coverage rule; smoothing only mixes covered
samples of the same tree. The mask may extend to the square halo corners,
so the existing max-radius XY padding remains conservative. No change to
point budget, cache format, forest range, or source geometry. F8 labels
masked vs circle. GPU cost and appearance require same-camera validation.

## Local surface reconstruction experiment
PROC4 defaults to IGOR_SURFACE_RECONSTRUCT=1 with the smooth resolve enabled.
The existing tiled resolve reads measured centers and chooses an anchor on the
front surface (favoring a same-layer measured center). A compact spatial,
depth and color weight reconstructs linear-light color from same-tree samples.
Weighted local least squares in normalized inverse depth estimates a plane
and normal; ill-conditioned/high-residual fits retain the anchor depth. The
fitted depth is bounded by the local measured depth range. Tiny uncovered gaps
can be filled only between opposing measured samples with matching tree ID,
close depth/color and bounded screen/world separation. Reconstructed pixels
are not used as new samples or Hi-Z occluders. Lighting uses the reconstructed
pixel position and fitted normal where supported. No temporal history or new
GPU pass/buffer. Binary masks are bypassed in this mode. IGOR_SURFACE_RECONSTRUCT=0
restores previous resolve; IGOR_SPLAT_MASKS=0 then selects its circular mode.
The 60M camera budget is a suggested test configuration, not a new default.
Reconstruction can smooth texture detail or bridge real small leaf gaps and
cost more ALU; image quality and GPU timing are not established until tested.

## Native Igor camera experiment (stage 1)
IGOR_NATIVE_VIEW=1 is the default for point rendering in this experimental
branch. The world camera uses its own IgorNative3d camera schedule instead
of Core3d, with clear, Igor forest, 2D Bevy UI and final presentation blit.
Its render layers are empty so Bevy 3D mesh visibility is not requested.
The camera no longer executes Bevy opaque, transparent, atmosphere or
post-processing passes. Bevy's RenderApp/device, attachment allocation,
UI and presentation remain, and installed plugins may still prepare render
resources globally. Game ECS, movement, collision and streaming are unchanged.
The native compositor supplies the standalone sky approximation, distance
fog and a temporary analytic sphere tangent to the reference forest region.
This is NOT the actual planet terrain: elevation, water, grass, other meshes
and terrain shadows have not been ported. Tree lighting/shadow maps remain.
The diagnostic sphere may intersect trees or change slightly between reference
regions. Default native visual settings are fixed radius 2, original smooth
resolve, no masks/reconstruction and pixel step 0.8. Half-count LODs, IDX4,
CPU pooling, cache, hard point budget and LOD history remain intact.
IGOR_NATIVE_VIEW=0 restores the previous hybrid camera on the next launch;
IGOR_POINT_FOREST=0 also retains the old explicit mesh baseline. F8 labels
Igor native PROC4. This isolates camera passes, not all Bevy GPU resource
preparation; do not interpret this as completion of the full renderer port.
Validate cargo check, UI, movement, actual camera schedule, scene presentation,
identical tree view/LOD, and timing against the hybrid baseline.
