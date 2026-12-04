# Parametric tree experiment

Hero Oak LOD0 converts to **1,326 tapered segments in 53,052 bytes**, or **79,584 bytes with reconstructed bark UVs**. Wood geometry shrinks by **14.80×** with the core records and **9.87×** with UVs. The textured model reuses 449,400 bytes of original foliage geometry, so the complete tree's geometry shrinks by **2.33×**. Sampled wood Chamfer distance is **2.19 cm** on a tree with a 20.23 m wood height.

![Original tree, original wood, extracted skeleton, tapered wood and textured reconstruction from two directions](hero-oak/comparison.jpg)

[Close-up of the bark and forks](hero-oak/bark-detail.jpg) · [AdTree visual comparison](hero-oak/adtree-comparison.jpg) · [JSON](hero-oak/tree.json) · [Geometry binary](hero-oak/tree.bin) · [UV binary](hero-oak/tree.uv.bin) · [Sweep metrics](hero-oak/metrics.json) · [AdTree metrics](hero-oak/adtree-metrics.json)

## Asset and methods

The experiment uses the [Igor Hero Oak LOD0](../../assets/models/hero_oak/igor/oak_lod0.glb), the project variant with external bark albedo and normal maps. The Woodland candidates each have 2,775 wood triangles, Tree Part 9 has 3,067, and the library English oak variant has 2,206. Hero Oak has 27,104 wood triangles, a crooked, flared trunk, multiple generations of branches, exposed roots and fine twigs. Its original GLB material `1` is `Aged_Oak_Bark`. Material `0` is the alpha-masked foliage, which the JSON references by source node, mesh and primitive. The visual comparison imports those original foliage primitives and materials.

- **AdTree** builds as a native C++ executable using Boost, system OpenGL/X11 libraries and the dependencies bundled upstream. Its GPL-3.0-or-later CLI accepts a Z-up wood point cloud and exports a graph of tapered cylinder axes and radii. The bundled `tree1.xyz` smoke test and the Hero Oak run both generated skeleton PLYs on Arch. [Upstream source and build instructions](https://github.com/tudelft3d/AdTree/tree/3ca1ad588158e492a61afee2c766863aede4c0e5) · [Algorithm paper](https://www.mdpi.com/2072-4292/11/18/2074)
- **TreeQSM** fits a hierarchical collection of cylinders and is a plausible choice for forest inventory scans. Its upstream setup uses MATLAB and parameter selection through `define_input`. I selected AdTree for the open-source Arch workflow. TreeQSM was evaluated from its published documentation. [TreeQSM project and quick guide](https://github.com/InverseTampere/TreeQSM)
- **GLB tube extraction** is the selected method for Hero Oak because the mesh contains intact cylindrical strips. The converter welds coincident positions within each material primitive, detects open annular strips by adjacency, and fits the center and mean radial distance of each ring. It keeps strip endpoints and splits a simplification interval when the error at a source ring exceeds 8 mm plus 10% of its radius. It attaches each strip to an eligible larger-base strip by projecting the new start onto the closest already fitted centerline. The whole asset runs from the GLB and material selection, without reading the procedural generator or branch parameters.
- **Automatic fallback** uses AdTree when a wood primitive fails annular-strip recognition. It supplies area-uniform surface samples and unique source vertices, rotates Y-up to Z-up, welds coincident PLY junctions, removes cycle edges with a deterministic shortest-edge spanning forest, and orients each component from a wide point near its base. It simplifies chains between graph junctions, preserves the root sentinel and assigns the nearest source triangle centroid's material when the wood has several materials. The XYZ, PLY and AdTree OBJ files live in temporary storage and are discarded.

## Measurements

| Source geometry | Vertices | Triangles | Attribute and index bytes |
| --- | ---: | ---: | ---: |
| Wood | 19,461 | 27,104 | 785,376 |
| Original foliage | 12,840 | 6,420 | 449,400 |
| Complete tree | 32,301 | 33,524 | 1,234,776 |

Bytes count the data values of vertex and index accessors used by the active scene primitives, using their original component widths. The totals exclude texture payloads, GLB metadata and buffer padding. The fixture uses independent geometry accessors for the two primitives. Whole-tree ratios include the original foliage geometry and use the segment and UV binaries for the replacement wood.

| Metric | GLB tube extraction | AdTree point-cloud fit |
| --- | ---: | ---: |
| Conversion wall time on Ryzen 7 5700X | ~0.9 s | ~15 s |
| Tapered segments | 1,326 | 25,057 |
| Geometry binary | 53,052 B | 1,002,292 B |
| UV sidecar | 26,532 B | 501,152 B |
| JSON | 338,479 B | 6,318,218 B |
| Wood compression, geometry only | 14.80× | 0.78× |
| Wood compression with UVs | 9.87× | 0.52× |
| Mean Chamfer distance | 2.19 cm | 7.49 cm |
| Mean squared Chamfer distance | 0.000846 m² | 0.013576 m² |
| Source → reconstruction, 95th percentile | 4.55 cm | 28.04 cm |
| Reconstruction → source, 95th percentile | 5.26 cm | 24.26 cm |
| Thin wood → reconstruction, 95th percentile | 3.06 cm | 7.96 cm |
| Thin wood samples within 2 cm | 70.24% | 29.36% |
| Thin wood samples within 5 cm | 99.99% | 87.14% |

The conversion time includes loading, topology recognition, fitting, UV fitting and export. The AdTree timing also includes sampling and subprocess execution, including the upstream CLI's incidental OBJ writes. Error measurement and Blender rendering are separate. The AdTree run supplied 167,694 points, retained 71,782 after AdTree's spacing filter, and produced 59,391 raw PLY edges.

Mean Chamfer is the average of both directional nearest-neighbor means over independent sets of 250,000 area-weighted surface samples. Mean squared Chamfer averages the two directional means of squared distance. Reconstructed sampling uses 24-sided transient surfaces, including caps and any overlap balls. Two independent samples of the original wood under the same budget give a **1.59 cm** mean Chamfer baseline. Thin wood is a separate 100,000-sample measurement over source triangles whose fitted ring radii average at most 4.5 cm. Surface coverage is a proximity measure and can credit a nearby branch.

The sweep method recovered all 404 source tube strips and linked them through 403 branch attachments and 922 exact continuation rings under one root. It retained 868.31 m of axis length compared with 867.71 m before simplification, and the extrema of the wood silhouette changed by at most 1.1 mm per axis. The AdTree preview shows a pinched base, excess material near major forks and a denser network of short offshoots. Its output has 9,738 terminal segments and 1,974.71 m of axis length.

## Segment format and point evaluation

Both binaries are little-endian. Each starts with a 12-byte header containing four signature bytes, `u16` version `1`, `u16` record stride and `u32` record count. Geometry signature `PTRE` uses the requested 40-byte record.

| Offset | Field | Type |
| ---: | --- | --- |
| 0 | `start` | `[f32; 3]` |
| 12 | `end` | `[f32; 3]` |
| 24 | `radius_start` | `f32` |
| 28 | `radius_end` | `f32` |
| 32 | `parent_id` | `u32` |
| 36 | `material_id` | `u32` |

Segment IDs are zero-based record indices and parents precede children. The root parent sentinel is `0xffffffff`. Coordinates are world-transformed glTF scene metres, Y-up. A child's `start` is the connection position. It can coincide with a parent's end or lie in the interior of its axis. The segmentation, material IDs, source hash, texture references and foliage primitive references are in the JSON. The `PTUV` sidecar has 20 bytes per segment and holds `u_start, u_end, v_start, v_end` as `f32` and signed `u_repeats` as `i32`. Texture data lives with the source GLB.

For GPU evaluation, derive a seam frame `(E, F)` at each endpoint and use axial parameter `t` from zero to one and angle `θ`. A ring evaluates as `Q(θ) = C + r (E cos θ + F sin θ)`. Interpolate `P(t, θ) = (1−t)Q_start(θ) + t Q_end(θ)`. The center axis stays straight and the cross section varies between its endpoint radii and orientations. Evaluate the side normal with `normalize(∂P/∂θ × ∂P/∂t)`. A renderer can derive the frames from the parent graph during preparation, cache them per species and evaluate surfaces at the sample budget set by its culling and LOD passes. Disk caps and any overlap balls have direct polar or spherical parameterizations. The two binaries contain the inputs for that evaluation. Blender tessellates them temporarily for the comparisons.

### Geometry at junctions

- A continuation with the same center and radius at the shared end uses a bisector plane and the exact same ring on both sides. A transported transverse basis gives matching positions for the same angle samples even at a bend. Radius can taper independently along both segments.
- A side branch starts on the parent centerline and its root disk overlaps the parent's solid interior. The parent can carry on through the junction and keep its own radius and UVs. At an exposed parent endpoint, the converter adds a small overlap ball for a side branch, bounded by the smaller collar radius and half the child length. Hero Oak uses one derived ball.
- To guarantee continuous discrete sampling along a shared ring under independent LOD, assign the ring the same angular phase and a common sample count, or derive all ring samples from one stable nested pattern. A smooth, single exterior at a fork could use a local implicit blend and suppress the covered surfaces. The experiment evaluates overlapping surfaces and some internal cap samples. Sharp folded joints, very short segments and zero-radius tips can still produce pinching or self-intersections.

### Bark at junctions

For the UV sidecar, use `U(t, θ) = mix(u_start, u_end, t) + u_repeats · θ/(2π)` and `V(t) = mix(v_start, v_end, t)`. On a recognized sweep, the integer repeat is inferred from angular agreement at the source rings. Each ring supplies its wrapped seam phase and median axial UV. The AdTree path uses transported frames, one angular repeat and one axial repeat per 3 m, starting each side branch at the parent's axial phase.

Hero Oak's 922 continuation rings have identical binary UVs on both sides. At retained source rings, across 29,000 endpoint samples, the 95th-percentile wrapped U residual is 0.0000076 repeats and the 95th-percentile V residual is zero. This checks endpoint coordinates. Forks still have independent angular charts and source texture phases, so their bark grain can show transitions. A branch collar blend or triplanar strip could soften these transitions for close views. The preview reapplies the source bark material, including the existing normal map.

## Limitations

- Recognition expects closed circumferential rings in open-ended, mostly circular triangle strips. Static meshes with caps, welded forks or other irregular topology can use AdTree. The importer supports uncompressed, dense accessors and static geometry.
- A nearby crossing can cause the attachment heuristic to choose the wrong parent. Geometry and authored UVs determine the fit and provide no semantic branch labels. Caps, round cross sections and projected attachments alter the source at roots and forks. The largest sampled excess on Hero Oak is 43.3 cm from a reconstructed wood sample to the nearest sampled source surface.
- Materials are matched by original GLB ID. The UV fit uses the base-color coordinates. Materials with different channels for different texture maps or non-repeating wrap modes can need their own mapping, and the Blender preview expects distinct, named wood materials. AdTree's procedural UVs preserve material identity with approximate texture placement.
- The secondary English oak LOD0 run produced 219 segments at 3.63 cm sampled Chamfer distance. Seven strips fell outside the attachment tolerance and remained separate roots. The Tree Part 9 fallback produced 23,169 segments at 10.29 cm with 35,000 surface samples and the source vertices. Its graph needed 39 cycle or duplicate edges removed. These runs used 50,000 samples per direction for Chamfer and show how fit and connectivity depend on the input.
- A batch smoke test exported all 30 library `tree_0_lod0.glb` variants through the sweep path, producing 79–386 segments per tree. Six exported with a single root. The other results retain multiple roots and require checking before their parent graphs are used for gameplay or simulation.
- The [standalone Colibri DNA demo](../../experiments/colibri-dna/README.md) contains the 10,000-instance PROC4 comparison. All measurements on this page are offline asset and geometry results.

## Reproduce on Arch Linux

The experiment ran on Arch with GCC 16.2.1, Boost 1.92.0, CMake 4.4.4, Python 3.14, NumPy 2.5.4, SciPy 1.18.1, Pillow 13.0.0 and Blender 5.2.2. From the repository root on `experiment/planet-parametric-trees`:

```bash
sudo pacman -S --needed base-devel git cmake ninja boost libglvnd mesa \
  libx11 libxext libxrandr libxinerama libxcursor libxi \
  python python-pip python-numpy python-pillow blender

work=$(mktemp -d)
git init "$work/AdTree"
git -C "$work/AdTree" fetch --depth 1 https://github.com/tudelft3d/AdTree.git \
  3ca1ad588158e492a61afee2c766863aede4c0e5
git -C "$work/AdTree" checkout --detach FETCH_HEAD
cmake -S "$work/AdTree" -B "$work/AdTree/build" -G Ninja \
  -DCMAKE_BUILD_TYPE=Release -DCMAKE_POLICY_VERSION_MINIMUM=3.5
cmake --build "$work/AdTree/build" --parallel 8
adtree="$work/AdTree/build/bin/AdTree"
mkdir -p "$work/smoke"
"$adtree" "$work/AdTree/data/tree1.xyz" "$work/smoke" -s || test "$?" -eq 1
test -s "$work/smoke/tree1_skeleton.ply"

python -m venv --system-site-packages "$work/python"
"$work/python/bin/python" -m pip install numpy==2.5.4 scipy==1.18.1
export PYTHONDONTWRITEBYTECODE=1
"$work/python/bin/python" -m unittest discover -s tools/parametric_trees -v

out=target/parametric-trees/hero-oak
"$work/python/bin/python" tools/parametric_trees/convert.py \
  assets/models/hero_oak/igor/oak_lod0.glb "$out" \
  --wood-material Aged_Oak_Bark --adtree "$adtree" --compare-adtree
blender -b --threads 8 --python-exit-code 1 \
  --python tools/parametric_trees/preview.py -- "$out" --baseline "$out/adtree"
```

The reproduction creates `tree.json`, `tree.bin`, `tree.uv.bin`, `metrics.json` and the three comparison images. The baseline outputs go to `"$out/adtree"`. The checked-in geometry references its original GLB relative to its own directory. Conversion timings vary across runs. Keep the GLBs and linked texture paths together when moving or processing a batch.

For other LOD0 assets, the CLI recognizes opaque materials named for wood, bark, trunks or branches. Override selection by repeating `--wood-material NAME_OR_ID`. Use `--method sweep` to require intact tube topology or `--method adtree` to run a point-cloud fit directly. This example processes the library and writes each result to a separate directory.

```bash
for glb in assets/models/vegetation/library/*/tree_0_lod0.glb; do
  species=$(basename "$(dirname "$glb")")
  "$work/python/bin/python" tools/parametric_trees/convert.py "$glb" \
    "target/parametric-trees/library/$species" --adtree "$adtree" || \
    printf 'Conversion failed for %s\n' "$glb" >&2
done
```
