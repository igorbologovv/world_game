# Cloud Tree hierarchical self-shadowing

Set `IGOR_CLOUD_TREE=1 IGOR_CLOUD_SET=config=S,material=hierarchical` when launching the game. Use `config=S,material=cone` for the baseline.

The surface resolve retains the cone material's view optical depth, opacity, and scattering model. It estimates sunlight at three scales.

- The root and up to two large billows from each prototype cast onto neighbouring instances. The renderer projects these ellipsoids along the sun vector and integrates their compact density kernels. Column depth accounts for caster size, extinction, and formation or dissolution. The contribution fades with separation.
- Inside one cloud, the existing cone integrates the larger billows in the density atlas. The winning octree cell refines the nearest part of that integral using its trilinear density. The correction fades at cell boundaries and when the cell is subpixel.
- The cell's cached, interpolated corner occlusion reduces the sky and ground contribution inside creases. The atlas supplies the broader sky and ground columns.

The renderer projects the casters and finds overlaps on the CPU, then integrates the optical depth on the GPU into a filterable 3D texture. Receivers use four probes per axis, with a single representative value for small projected clouds and a continuous blend between the two as the cloud approaches the camera. The surface resolve interpolates the probes in local space. The cache refreshes when the sun, the submitted clouds, or receiver detail changes. The fine-cell term uses the current local sun vector directly. Each optical depth responds continuously to sun movement without angle bins. The cloud population, octree extraction, single-pixel rasterizer, and view opacity are shared with the cone baseline.

Neighbour shadows use the cloud population submitted for the camera, so casters outside that set do not contribute. The coarsest orbital clouds can cover a large area with one probe tile. The per-pixel volumetric near-field handover uses the existing volume material. Use `mat_debug=6` for neighbouring-cloud sunlight visibility and `mat_debug=7` for local ambient visibility.

## Reproduce the comparison

Run the passes serially on one adapter. The commands freeze the population and sun so that the two materials see the same clouds. The ignored game integration test gathers 30 samples per pose after geometry settles and writes screenshots and timestamp medians.

```bash
for material in cone hierarchical; do
  WGPU_BACKEND=vulkan IGOR_CLOUD_TIME_SCALE=0 CLOUD_SUN_SECONDS=0 \
    CLOUD_CAPTURE_SIZE=1600x900 CLOUD_CAPTURE_DIR="target/cloud-hierarchical/$material" \
    IGOR_CLOUD_SET="config=S,material=$material,counters=1" \
    cargo test --release --locked --offline -p world-client \
      cloud_tree_planetary_sweep -- --ignored --nocapture
done
```

Set `CLOUD_CASE=05-among-clouds CLOUD_SUN_STEP=12` to move the sun through 360 seconds of celestial time during the same 30 measured frames. The test saves a sequence at five-frame intervals for visual comparison.

## Fixed-sun results

AMD Radeon RX 6750 XT, Vulkan RADV, 1600×900. The nine views exercised all six population tiers. The orbital view submitted 2,471 clouds, of which 1,972 drew. Drawn cloud counts matched in every view. Eight fixed-sun views matched covered-pixel counts exactly. The among-clouds run differed by 10 pixels out of roughly 529,000 after asynchronous streaming settled.

| View | Clouds drawn | Covered pixels | Resolve ms, cone | Resolve ms, hierarchical | Cloud GPU span ms, cone | Cloud GPU span ms, hierarchical |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| Ground | 498 | 316,502 | 0.774 | 0.734 | 5.266 | 4.757 |
| Ground horizon | 499 | 241,379 | 0.597 | 0.572 | 3.836 | 3.545 |
| Ocean | 437 | 251,064 | 0.599 | 0.668 | 3.588 | 3.881 |
| Backlit ocean | 1 | 427,231 | 0.811 | 0.922 | 7.101 | 8.022 |
| Among clouds | 588 | 529,186 / 529,196 | 0.778 | 0.825 | 8.677 | 8.878 |
| Above clouds | 613 | 157,435 | 0.656 | 0.733 | 3.336 | 3.640 |
| High altitude | 578 | 93,573 | 0.826 | 0.925 | 3.314 | 3.583 |
| Near space | 374 | 165,618 | 0.794 | 0.873 | 4.214 | 4.479 |
| Orbit | 1,972 | 17,172 | 0.342 | 0.367 | 3.145 | 3.188 |

The change in resolve time ranged from -0.040 to +0.111 ms across the poses. Cloud GPU span includes rasterization, coverage diagnostics, compositing, and any shadow-cache bake. Changes in that span include run-to-run variation in the rasterizer. CPU prepare includes projecting the casters, finding receiver overlaps, and uploading them when the cache needs a refresh.

The cloud-level capture shows deeper separation between neighbouring billows and darker cavities, with the largest differences on clouds receiving a shadow from another instance. The backlit cloud retains its bright thin edges. Near space shows the strongest darkening in overlapping clusters, where the coarse caster representation can shade a broad area.

## Moving sun

The sun advanced by 12 celestial seconds per frame while the cloud population was frozen. The shadow-only captures show the projected shadow moving across the receiver as the sun turns.

| View | CPU prepare ms, cone | CPU prepare ms, hierarchical | GPU shadow bake ms | Cloud GPU span ms, cone | Cloud GPU span ms, hierarchical |
| --- | ---: | ---: | ---: | ---: | ---: |
| Among clouds | 6.55 | 7.17 | 0.059 | 8.603 | 9.079 |
| Orbit | 1.96 | 5.54 | 0.409 | 3.167 | 3.624 |

The original CPU-only bake brought moving-sun orbital preparation to 34.2 ms. The GPU version moves the per-probe integration out of CPU prepare. The remaining orbital CPU cost includes building and uploading the overlaps for the full submitted scene.
