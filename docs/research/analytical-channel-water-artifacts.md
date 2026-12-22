# Analytical channel water artifacts

The saved seed-42 demonstration has four independent downhill traces and
565 analytical terrain deformations on the 130 m base lattice. The exact
height field and the prescribed water stages were retained for this
investigation.

## Measured traces

| Trace | Length (m) | Initial stage (m) | Terminal stage (m) | Geometric result |
|---|---:|---:|---:|---|
| 1, main | 810.9 | 111.571 | 81.671 | Stops near the shared local minimum |
| 2, west | 436.7 | 110.131 | 99.886 | Stops 11.03 m from trace 1 |
| 3, east | 514.6 | 108.625 | 81.671 | Converges with trace 1 near their shared minimum |
| 4, downstream | 294.6 | 83.863 | 72.053 | Starts from its own source downstream |

All four saved water stages are non-increasing along their individual
traces. The first and fourth traces are separated by 110.34 m at their
closest endpoints, with the downstream source stage 2.192 m higher
than the upstream termination stage.

The terminal analytical gradient magnitudes range from 0.000101 to
0.000482 m/m. At each terminal, all 16 sampled neighbours on a 0.1 m
radius ring are higher, by at least 0.000055 m. The traces stop near
local low points at the integrator's numerical resolution.

## Water walls

The water mesher independently assigns each grid vertex the stage of the
nearest projected river segment. The demo gives every station a 40 m
bankfull width, and the renderer searches a corridor with a 30 m
half-width. This allows adjacent, disconnected traces to influence the
same terrain triangles.

The west trace ends before entering the main trace. Its closest distance
to the main trace is 11.03 m and their saved stages there differ by
3.606 m. The mesher joins vertices assigned to either side of this
stage discontinuity. As terrain resolution increases, that transition
occupies a shorter horizontal distance.

Measurements around the west near-miss:

| Terrain LOD | Largest bed interpolation error in wet triangle samples | Maximum water mesh edge slope (m/m) |
|---|---:|---:|
| 16 | 1.939 m | 1.165 |
| 17 | 0.547 m | 2.331 |
| 18 | 0.149 m | 4.654 |
| 19 | 0.038 m | 9.299 |

A slope of 9.299 m/m corresponds to about 84 degrees. These steep
facets account for the apparent vertical water walls. The incompatible
stages come from the prescribed demonstration data, and the connecting
facets come from the mesher's nearest-segment assignment and triangle
construction. Increasing terrain resolution reduces the bed error
while sharpening the water stage discontinuity.

## Discontinuities and square ends

The main and east traces stop near the same local minimum; the
downstream trace begins at a separate source. The gap between their
water records exceeds the combined 60 m corridor widths by approximately
50 m. The dry interval is therefore present in the input to the mesh.

The clipping scalar in the renderer is the minimum of water depth
and remaining distance to the corridor boundary. When the second term
reaches zero before the first, the mesh terminates while the water
still has positive depth. Around the main terminal point, diagnostic
clipping produced positive-depth boundary vertices with as much as
2.163 m of water remaining at LOD 18 (3.757 m at LOD 16).
These edges are artificial ends of the supplied water footprint.

## Jagged shorelines

Terrain and water use the tile's 20 by 20 triangle grid. The analytical
field can be much narrower than a tile's effective sample spacing.
A triangle whose vertices miss the incised bed can consequently omit
the wet area or place the clipped shoreline away from its continuous
position.

The following measurements compare the exact analytical bed at triangle
barycentres against the interpolated terrain triangle bed, with the
water stage held fixed. They were collected in the local tiles around
the narrow west tributary; the physical extent of these tile
neighbourhoods varies with LOD.

| Terrain LOD | Largest interpolated bed error | Wet/dry classification changes |
|---|---:|---:|
| 16 | 1.840 m | 62 of 99 wet samples |
| 17 | 0.738 m | 26 of 292 wet samples |
| 18 | 0.205 m | 4 of 473 wet samples |
| 19 | 0.053 m | 1 of 877 wet samples |

This isolates terrain sampling as a cause of the distant jagged
shoreline. The nearest-segment stage switches introduce additional
shoreline discontinuities near disconnected traces.

## Debug view

The demo exports all 24,272 actual integrator vertices in
`flow-debug.csv` before water-station thinning. Its namespace header
identifies the exact saved landscape. Four green rings show trace
sources, red crosses show their terminal locations, colored arrows
show downstream travel, and the yellow diamond identifies the
geometric convergence of traces 1 and 3. These independent paths
were never merged by a network solve.

Start the overlay using `--flow-debug on` or press F5 while viewing the
demo. The x-ray overlay shows the trajectories at their actual bed
heights, independent of water visibility.

## Reproduce

From the repository root, regenerate the demonstration and debug data:

```bash
cargo run --release --offline --manifest-path vendor/igor-renderer/Cargo.toml \
  --example landscape_deformation_demo -- .igor-cache/analytical-deformation-demo
```

Measure the terrain and water interpolation using the existing mesher
and exact saved terrain:

```bash
cargo test --locked --offline -p world-terrain --lib \
  inspect_demo_water_geometry -- --ignored --nocapture
```

Capture the interactive debug overlay in the headless Vulkan harness:

```bash
WGPU_BACKEND=vulkan cargo test --locked --offline -p world-client \
  analytical_flow_debug_render -- --ignored --nocapture
```

The screenshot is written to
`.igor-cache/analytical-deformation-demo/flow-debug.png`.

The diagnostic samples reuse the existing stage selection and clipping
functions. The terrain deformation, hydrology, prescribed stages and
rendering geometry remain as in the original demonstration.
