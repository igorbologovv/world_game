# Mountain-to-coast watershed pilot

Run this from `/home/igogo/world-client`. The experimental mode uses seed 42, its
default geography and sea depth, and the native multiscale terrain.

```sh
cargo run --release --locked -p world-client -- \
  --planet geography --seed 42 --hydrology watershed \
  --latitude-deg 4.162738 --longitude-deg -103.581261 \
  --view ground --eye-height-m 90 --heading-deg -159.4
```

Use `--watershed-erosion analytical` to see the analytical grading alone.
The default watershed setting, `--watershed-erosion evolved`, adds the local
landscape evolution pass. Use `--hydrology off` for the native reference.
The existing planetary river generators remain available under
`--hydrology on`.

For close views of a diffuse headwater and a spring-fed source, launch each
command from `/home/igogo/world-client`.

```sh
cargo run --release --locked -p world-client -- \
  --planet geography --seed 42 --hydrology watershed --watershed-erosion evolved \
  --latitude-deg 4.141129 --longitude-deg -103.449102 \
  --view ground --eye-height-m 18 --heading-deg 60.2 --tilt-deg -14

cargo run --release --locked -p world-client -- \
  --planet geography --seed 42 --hydrology watershed --watershed-erosion evolved \
  --latitude-deg 4.439644 --longitude-deg -103.258105 \
  --view ground --eye-height-m 18 --heading-deg -119.9 --tilt-deg -26
```

## Drainage and terrain

The refined survey selects a 368 km² catchment with a 50 km main stem and
48 rendered courses. The climatology supplies about 37 m³/s at the mouth.

- Survey native heights in a 235 km square around the candidate coastline.
  The drainage graph uses a 210 m grid and treats the survey boundary and
  ocean as independent exits. The selected basin must close before the
  survey boundary. Re-evaluate the candidate's grid edges at a 46 m
  footprint and route again before accepting a coastal mouth. Locate the
  outlet on the fine coastal marine contour.
- Accumulate the native annual climate runoff over the basin. Use contributing
  area and slope to place channel heads, and fade the visible channel and its
  incision into the upstream hollow. Trace a fine subcell valley axis
  perpendicular to the local flow direction and keep shared confluences.
- Grade the valley floor toward a discharge-dependent profile with geology
  and terrain bounds. The evolved variant applies 14 passes of localized
  sediment export and deposition with longitudinal hillslope relaxation.
  Survey each bank independently for confinement. At the rendering footprint,
  blend rock-wall toes, broad alluvial floors, and channel beds into the native
  terrain. Divide crests limit broad deformation. A narrow, surveyed
  channel can clip a corner of the coarse basin mask.
- Reuse the renderer's bend synthesis where the surveyed floor has room.
  Damp bends locally against banks and around confluences. Discard paths that
  still cross an accepted course and retain their catchment runoff.
- Fit the final upstream section to the surveyed hollow after fixing the course
  and its junctions. Diffuse headwaters accumulate flow and deepen downstream.
  Where a convergent rocky hollow can intercept groundwater, a short dry draw
  leads to a spring outlet and a shallow seepage apron. The fitted stage falls
  toward the downstream channel, and the bed and banks use the same wet width
  as the water surface.
- Stream water at the fitted stage and clip the full surface at tile edges.
  Water tapers out as its channel falls below the tile's sample spacing, and
  the terrain depth test determines the shoreline.

The pilot is a regional experiment in mean-flow morphology. The rendered
channel lacks a transient flood or sediment simulation. The selected basin
connects to one sea outlet and does not exercise lake, braid, or delta
generation. The native terrain and cloud and ocean systems serve both A/B
views. Outside the pilot's watershed, surveyed channel sections, and
immediate outlet apron, terrain samples match the native elevation
bit for bit.

## Repeat the visual comparison

The existing Vulkan capture test accepts the experimental mode and fixes
the camera elevations to the native bed for the comparison.

```sh
export GEOGRAPHY_SEED=42
export RIVER_VIEWS='headwater:4.141129:-103.449102:60.2:18;spring:4.439644:-103.258105:-119.9:18;source-approach:4.401581:-103.206604:19.7:52;mouth:4.073560:-103.679816:-100.5:105'
HYDROLOGY=watershed WATERSHED_EROSION=evolved RIVER_GROUND_TILT=-24 OCEAN_CAPTURE_DIR=/tmp/watershed-evolved \
  cargo test --release --locked -p world-client geography_rivers -- --ignored --nocapture
```

Run it with `HYDROLOGY=off` and an independent output directory for the
native reference, or with `WATERSHED_EROSION=analytical` for the graded
watershed. The log prints the surveyed mouth, basin area and discharge,
profile bounds, and the field positions along the rendered main stem.
