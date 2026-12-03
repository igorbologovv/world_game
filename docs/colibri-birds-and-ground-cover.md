# Colibri birds and ground cover

`IGOR_BIRDS=1` adds tropical birds. `IGOR_GROUND_COVER_HORIZON=1` extends the terrain's vegetation shading from the point-cloud handoff to the horizon. Either flag works independently.

```sh
IGOR_PLANT_POINTS=1 IGOR_BIRDS=1 IGOR_GROUND_COVER_HORIZON=1 \
cargo run --release --locked --offline -p world-client -- --spawn palm-coast
```

Add `IGOR_BIRD_INSPECT=1` for six enlarged birds in two rows ahead of the first-person camera. From left to right, the upper row shows the scarlet macaw, blue-and-yellow macaw and emerald parakeet. The lower row shows the turquoise kingfisher, white-tailed tropicbird and brown booby. Press **V** to switch to first person from the map, or **T** for the free camera.

## Birds

Local planet-space cells select species and routes from elevation, climate, freshwater and coastal exposure. Solitary birds fly low enough to approach branches. Flocks fly in loose formations with individually phased wingbeats and glide between bursts. At close range the head, tail, wing roots and individual flight feathers move independently. Distant wings and tails use consolidated clouds sampled from the same analytic feather surfaces. The existing screen-space selector chooses the point prefix for every component.

Tree templates record upward-facing branch contacts during loading. Birds approach those contacts, tuck their wings, and take off when the explorer comes within 13 m. Tree models backed solely by a scan have no branch contacts. Geometry preparation and terrain clearance checks run on workers. Bird instances send transforms to the shared Colibri point pass.

## Ground cover

With `IGOR_PLANT_POINTS=1`, detailed plants hand off to compact point clusters between roughly 66 and 110 m. Cluster tiles use the same canonical sites and authored plant samples, and share compact templates for the procedural undergrowth. The background placement traverses each patch in a distributed order so a dense coastal reed bed uses its budget across the patch. Each tile caches its point geometry. The renderer selects a progressive prefix by projected surface area, then fades each plant as its projected span approaches a pixel. At 1280 × 720, the tested coastline camera requested clusters to about 1.8 km. Individual plants fade at different distances according to their size.

The terrain material adds atlas coverage as smaller plants become subpixel, using view depth and focal length. Taller plants can still contribute point silhouettes during that handoff. Regional atlas tiles crossfade within overlapping footprints. The atlas filters premultiplied color and coverage by projected footprint and adds a mipmapped relief texture where visible. The finest 12 m tiles summarize deterministic local plant patches. The 100 m and 780 m layers and planet-wide cubemap estimate coverage from the same habitat and flowering rules. All projections use planet-space directions, including after a floating-origin change.

## Validation

Run the offscreen sweep on a Vulkan adapter with the desired flags.

```sh
WGPU_BACKEND=vulkan IGOR_PLANT_POINTS=1 IGOR_BIRDS=1 IGOR_GROUND_COVER_HORIZON=1 \
cargo test --release --locked --offline -p world-client colibri_fauna_horizon_sweep -- --ignored --nocapture
```

The sweep captures ground movement, fast flight, an inland mountain view and movement across a floating-origin cell boundary in `target/fauna-horizon/`. It reports median and p95 CPU frame-update time, update-plus-GPU-wait frame time, opaque GPU pass time, and Colibri point GPU pass time, in that order. On runs with only ground cover enabled, it also alternates the terrain shader contribution at a fixed camera pose and reports the two opaque GPU medians. To time the birds on their own, enable birds with `IGOR_PLANT_POINTS=0` and leave the other insect flags unset. `IGOR_BIRD_STATS=1` reports bird extraction time. `IGOR_GROUND_COVER_STATS=1` reports atlas update and tile preparation times.

### RX 6750 XT offscreen results

At 960 × 540 with the small-plant point renderer and the original insect populations enabled, CPU frame-update medians and p95 update-plus-GPU-wait times were as follows. The four pacing columns use the same camera paths, in milliseconds.

| Enabled features | CPU update median range | Ground p95 | Flight p95 | Mountain p95 | Origin crossing p95 |
| --- | ---: | ---: | ---: | ---: | ---: |
| Baseline | 4.24–4.96 | 15.96 | 16.79 | 18.26 | 21.60 |
| Birds | 4.41–4.92 | 21.32 | 18.50 | 17.80 | 20.77 |
| Horizon cover | 4.47–5.19 | 21.71 | 18.72 | 18.58 | 23.06 |
| Both | 4.34–5.50 | 15.40 | 18.78 | 18.47 | 22.60 |

Bird extraction was about 0.02 ms CPU on active routes. With the bird renderer isolated, the point pass medians were 0.018–0.022 ms GPU across the three active scenes. At a fixed flight pose, the opaque pass median was 3.847 ms without the horizon contribution and 3.923 ms with it. These are offscreen samples with the point-forest option disabled for matched pacing runs. Regional tile preparation runs on background workers and atlas transfers happen as tiles arrive. Travel into new terrain can still affect frame pacing.


### Extended ground cover at the coastline

At 1280 × 720 on the RX 6750 XT, the matched 72 m coastline view used a 64 MiB plant point cache before and after the extension. Median plant GPU time was 0.025 ms before and 0.325 ms after. Median offscreen frame time changed from 12.649 to 14.618 ms, and p95 from 15.192 to 16.470 ms. At 138 m camera height, the plant pass still drew the compact cover and took 0.328 ms median. Geometry uploads settled to zero bytes per frame in both views. The point forest was disabled for these measurements.

```sh
WGPU_BACKEND=vulkan IGOR_POINT_FOREST=0 IGOR_PLANT_POINTS=1 \
IGOR_GROUND_COVER_HORIZON=1 IGOR_PLANT_GPU_STATS=1 \
TERRAIN_CAPTURE_CASE=coastline TERRAIN_CAPTURE_VIEW=along-shore,along-shore-high \
TERRAIN_CAPTURE_DIR=target/coast-cover-after \
cargo test --release --locked --offline -p world-client terrain_material_sweep -- --ignored --nocapture
```
