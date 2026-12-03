# RGB tree scans in the planetary forest

`IGOR_REAL_TROPICS=1` replaces breadfruit variant 0 with Brosimum and
bigleaf mahogany variant 0 with Ficus. Their catalogue slots keep the
same sites, yaw and uniform instance variation. The packed models use
trunk anchors measured from the scans. They retain the import's uniform
scale and use the offline-reconstructed colors in each IGP palette.

Run from the repository root:

```sh
IGOR_REAL_TROPICS=1 IGOR_POINT_FOREST=1 IGOR_PLANT_POINTS=1 IGOR_NATIVE_VIEW=0 \
IGOR_PROCEDURAL_POINTS=4 IGOR_DENSE_POINTS=60000000 IGOR_GPU_BUDGET_MIB=6144 \
IGOR_FOREST_FUSED=1 IGOR_FOREST_SPATIAL_LOD=1 IGOR_FOREST_HIERARCHY=1 \
IGOR_FOREST_PACK_JOBS=1 IGOR_FOREST_PACK_SEGMENTS=1 IGOR_FOREST_SHARED_RECIPES=1 \
IGOR_FOREST_SMALL_HEADERS=1 IGOR_FOREST_LIVE_Z=1 IGOR_FOREST_FAR_BANDS=1 \
IGOR_FOREST_STABLE_NORMALS=1 IGOR_FOREST_SHADOW_BASIS=1 IGOR_SCAN_PIXEL_STEP=0.55 \
cargo run --release --locked --offline -p world-client -- --spawn palm-coast
```

The two IGP caches are loaded as shared templates alongside the existing
procedural catalogue. Fused rendering requires native 64-bit GPU atomics,
with the separate passes available on other devices. The scans cast
shadows from their IGP geometry and use the same spatial LOD planner.
Within 48 m, `IGOR_SCAN_PIXEL_STEP` defaults to 0.55 pixels and can select
a finer camera LOD without changing the model or the shadow LOD.

The scanned palettes are tagged as photographed sRGB. The renderer averages
scan colors in linear light and applies a bounded neutral response to the
current sun and shadows, since the capture already includes illumination.
It estimates screen-space normals from depth-compatible points of the same
tree at two scales and reduces directional shading where they disagree.
Stable recipe normals still apply to recipe models. Isolated clipped
highlights are recovered only where nearby, non-clipped measurements from
the same surface support a replacement. The filter neither fills holes nor
changes the palette. Set `IGOR_SCAN_RAW_RGB=1` to compare the unfiltered
scan palette in the scene with scan relighting disabled.

The raw-cache color audit compared the LAS RGB fields and the full LOD0 palette index
histograms. The import's high-byte conversion yields RGB8 in R, G, B order.
The expected quantized histograms matched both packed files exactly. Mean
absolute channel error was 2.8–3.1 RGB8 levels for COL and 2.4–2.7 for PER2.
Near-white neutral returns were already present in the LAS files (3.6% for
COL and 7.9% for PER2). Two reference projections also showed smaller
coverage losses at coarser LODs. Those gaps can expose the sky, but they
cannot account for highlights already present in covered pixels.

Set `IGOR_REAL_TROPICS_CACHE` if the prepared cache directories have been
moved. Leave `IGOR_PACKED_60M` and `IGOR_PACKED_60M_CACHE` unset for the
full catalogue in the command above. If the external legacy 16-model IGP
set is installed, both scans can also replace their matching slots in that
mode. Neither mode invokes the LAS importer.

## Reconstructing scan color

The reconstruction reads an existing `samples.iglas` companion. It uses
covariance at two spatial scales and reliable green and brown RGB evidence
to separate foliage from wood. Color comes from material-compatible point
neighborhoods weighted by distance, surface normals and source confidence.
Only measured returns contribute color evidence. The generated samples
inherit the reconstructed local color.

The exposure estimate uses log linear luminance over wider neighborhoods
with separate targets for foliage and wood. The reconstruction retains
bounded local luminance and chroma variations and attenuates isolated color
deviations. Where clipping or grayscale capture leaves too little evidence,
it estimates color from broader neighborhoods and material priors. PER2's
upper crown has particularly sparse chroma evidence.

Build the offline utility once from the repository root.

```sh
cargo build --release --locked --offline -p world-vegetation --example reconstruct_tree_albedo
```

Generate and inspect the previews for both scans before packing.

```sh
tool=target/release/examples/reconstruct_tree_albedo
col=.igor-cache/tropical-las/pc_COL_tlscls_1cm_SOR_6_10-0e631b4b3a61d10a
per=.igor-cache/tropical-las/pc_PER2_clstls_1cm_SOR_6_10-4d56b4fbf7d21bd7

"$tool" preview "$col" "$col-albedo-v1"
"$tool" preview "$per" "$per-albedo-v1"
```

Each PNG shows source RGB, reconstructed RGB and material assignment from
left to right. The panels share a depth-tested projection of the same
points. The `front.png` and `side.png` show the full tree, and
`detail.png` shows branches and foliage at closer range.

```sh
"$tool" pack "$col" "$col-albedo-v1"
"$tool" pack "$per" "$per-albedo-v1"
```

The pack step requires the previews and checks every page against the
source IGP. Point coordinates, block bounds and metadata, LOD counts, and
spacing must match before it publishes the new cache. The input directories
keep the measured RGB and original IGP files. The `-albedo-v1` directories
contain the corrected samples and the rebuilt caches used by the two scan
slots. Every corrected companion has all 60,000,000 sample records in their
original order, with RGB as the only changed field.

## Reproducing the raw import

The importer runs offline and takes uncompressed, already segmented LAS
1.2–1.4 color point clouds in meters. It builds one scan at a time and
does not load Bevy's app or create GPU resources.

```sh
cargo run --release --locked --offline -p world-vegetation --example import_las -- \
  .igor-cache/tropical-las \
  assets/source/vegetation/tropical-tree-scans/pc_COL_tlscls_1cm_SOR_6_10.las \
  assets/source/vegetation/tropical-tree-scans/pc_PER2_clstls_1cm_SOR_6_10.las
```

The cache directory name includes a key over the LAS bytes and converter
sources. A repeated import validates and reuses the saved model. For each
source, the directory contains:

- `model.igp`: the existing IGP00001 layout, including 60,000,000 LOD0 points,
  Morton-ordered blocks, the 256-color palette and the existing coverage-based
  quarter-size LOD series. The packed position and photographed RGB are
  quantized by this format.
- `samples.iglas`: the 60,000,000 LOD0 samples before IGP quantization, in
  preprocessing order. It retains the measured LAS coordinate integers and
  16-bit RGB, with normals for use by a later offline or runtime consumer.
- `manifest.txt`: retained, discarded and generated point counts, normal
  coverage, LOD counts, page limits and the packed coordinate transform.

The importer rejects withheld points and known non-vegetation LAS
classifications, including ground. The two inputs are the publisher's
isolated tree clouds. They do not have semantic labels, so the cleanup also
keeps the largest connected component of occupied 24 cm cells to discard
detached returns. It does not cut by height and retains the buttresses
and PER2's host tree. This cleanup cannot reliably distinguish attached
epiphytes or other touching surfaces by species.

The workers fit surface normals by local covariance within 3 cm cells. Sparse
cells can use adjacent cells and a deterministic orientation or a directional
fallback when geometry is underconstrained. New points are interpolated only
inside short, color-compatible intervals between measured returns in the same
cell that agree with a confident plane. This keeps additions near observed
surfaces without creating triangles or sampling across larger gaps. It cannot
reconstruct areas hidden from the original scanners.

IGLAS001 is little endian. The 64-byte header is the eight-byte ASCII magic,
the retained count and total count (two `u32` values), three `f64` LAS scales
and three `f64` LAS offsets. Each 20-byte record holds three `i32` LAS
coordinates, three `u16` RGB channels and a two-byte octahedral unit normal in
Colibri axes (low byte X, high byte Y). Retained measurements precede
generated samples. It is not in packed page or LOD order. Convert LAS position
to meters with `integer * scale + offset`. To reconstruct the position sent
to the packer, subtract `las_bounds_origin`, rotate LAS (X, Y, Z) to Colibri
(X, Z, −Y), subtract `colibri_local_min` and multiply by
`colibri_uniform_scale`.

For source credits and license terms, see the
[scan inventory](../assets/source/vegetation/tropical-tree-scans/README.md).

The raw caches are under `.igor-cache/tropical-las/` in this checkout.

| Scan | Cache directory | Measured returns kept | Points added | LOD0 |
| --- | --- | ---: | ---: | ---: |
| COL | `pc_COL_tlscls_1cm_SOR_6_10-0e631b4b3a61d10a/` | 59,211,930 | 788,070 | 60,000,000 |
| PER2 | `pc_PER2_clstls_1cm_SOR_6_10-4d56b4fbf7d21bd7/` | 29,984,221 | 30,015,779 | 60,000,000 |

Both caches contain ten LODs, ending at 229 points. The existing cache
reader validated all pages, and a second invocation reused both caches.
The retained coordinate and RGB records were checked against the LAS
files. Before IGP quantization, the 60 million sample records occupy
59,999,981 distinct positions for COL and 59,994,989 for PER2. Quantization
merges some nearby positions in the packed view.

The source LAS files contained no ground-classified returns. The component
filter discarded 4,592 detached points from COL and 1,230 from PER2.
Peak resident memory for both sequential imports was about 2.5 GiB.
