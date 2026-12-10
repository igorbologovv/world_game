# Planetary cloud distribution and far-field LOD

`IGOR_CLOUD_TREE=1` places Cloud Tree instances from the regional weather model and the recursive placement hierarchy. Beyond the instances' range, a continuous far field takes over from them. It is on by default; `IGOR_CLOUD_FAR=0` disables it for comparison.

## Weather and organization

The weather fields that set cloudiness are stretched downwind:

| Field | Along wind | Across wind |
| --- | --- | --- |
| Mesoscale | 300 km | 120 km |
| Local | 90 km | 30 km |
| Organization | 60 km | 20 km |

Cloudiness combines these fields with a band term and cloud streets. Occupied hierarchy cells therefore cluster into elongated fields with wide clear regions between them, instead of a uniform scatter. Neighbouring members of a cluster are joined by translucent bridge veils. A bridge's midpoint is weighted by each member's full size, so it stays attached to both members as they grow and fade.

## Morphology by layer

| Archetype | Height above the regional cloud base | Character |
| --- | --- | --- |
| Cumulus, scraps, masses, clusters | −0.1 to 0.9 km (layers at 1.5–3.6 km) | Opaque cores with translucent shells |
| Band | 0–0.5 km | Long wind-aligned rolls |
| Veil | 2.8–4.5 km (5 km layer) | Translucent sheets (extinction 0.06–0.10, about τ 1–3 through the sheet) |
| Cirrus | 8.6–11 km (11 km layer) | Thin ice streaks near the surface threshold (extinction 0.015–0.025, mostly shells) |

The archetypes are defined in `igor_renderer::cloud_tree::archetype`. Cumulus, masses, clusters, towers and remnants vary their along-wind stretch by seed. The stretch redistributes the root’s horizontal footprint around the same base area and vertical scale. Their crowns build around an uneven shoulder with a tapering side, and their broad lobes stretch along the local wind. Fewer branch candidates and wider variation in billow size give larger shapes room to read between the smaller ones. Sheets, cirrus and organized rolls retain their original profiles.

## Wind

Each altitude layer rotates rigidly about its own axis. A divergence-free regional flow is added on top. It comes from one octave of a stream function with an amplitude of 3 km of displacement. Each cluster samples the flow once at its centre, so connected masses move as one body. There are no per-cloud random velocities. In the unit test, clouds within 40 km of each other differ by about 0.24 m/s, while the flow varies by about 1.7 m/s across the region.

## Far field

`world-terrain` bakes the far field on a background thread. It rebuilds when the camera's nadir moves 18 km or after 30 s of weather time; the first build is synchronous. A bake takes about 170–280 ms. The map is defined in the reference wind frame. Each frame, the renderer turns it by `set_far_orientation`, so the far field drifts with the wind between bakes.

- **Levels.** Five azimuthal-equidistant maps around the nadir, with arc radii of 180, 450, 1100, 2700 and 6000 km. Each map is 256² texels.
- **Channels.** Five channels share the maps: cumulus and scraps, masses and bands, clusters, belts, and veils with cirrus. Each channel stores the optical depth that preserves the transmittance of its clouds, together with the low and high layer heights. The renderer draws each channel with one minus the presence of the instances it replaces. The instances fade out over the same range in which the field fades in, so the transition neither doubles up nor leaves a gap. The test `channels_complement_instance_presence` checks this for every far tier.
- **Handoff.** The range fade starts at 72% of each channel's limit. Cumulus hands off by 70 km, masses and bands by 150 km, clusters by 260 km, belts by 360 km, and veils and cirrus by 240 km. The projected-size fade can take over sooner, as the typical diameter falls from 17 to 6.5 host pixels. The renderer and population share these thresholds.
- **Bake.** A hierarchy cell that spans at least 3 texels is splatted as oriented Gaussians. The bake measures each prototype’s horizontal density moments, transforms the footprint with wind and placement, and keeps its integrated optical weight. Smaller cells contribute the statistical expectation of their tier: the occupancy probability times the calibrated opaque area. This keeps silhouettes, clear gaps and the mean optical thickness while the camera recedes, without keeping thousands of individual objects.
- **Render.** `igor_renderer::cloud_tree` marches the shell at reduced resolution after the instance composite, then upsamples it over the host colour.
  - **Occlusion.** The march stops at the host depth, at either opaque surface layer and at the bottom of the shell.
  - **Lighting.** It uses the instance slab lighting and the `CloudTone` shaping, plus per-pixel aerial perspective, which reduces contrast with distance.
  - **Detail.** The far pass carries the map’s continuous optical depth across each field and adds two wind-stretched erosion octaves where the map benefits from structure. The smaller octave fades between 80 and 210 km, and the renderer blends toward coarser map levels as the projected texels shrink.
- **Adaptive resolution.** The march scale moves between 1/2 and 1/4 to keep the pass within `far_budget`.

| `IGOR_CLOUD_SET` override | Default | Effect |
| --- | --- | --- |
| `far=0` | on | Disable the far pass in the renderer. |
| `far_steps=N` | 40 | Most march steps per pixel. |
| `far_scale=N` | 0 (adaptive) | Fix the march resolution divisor. |
| `far_budget=MS` | 1.5 | Target milliseconds for the adaptive scale. |
| `far_occlude=0` | on | Ignore host depth and cloud cores. |

## Original far-field measurements

These measurements come from an AMD Radeon RX 6700-class GPU (Navi 22) with Vulkan, 1600×900 captures, and 30-frame timestamp medians. "Baseline" is the tonality commit with the far field off.

| View | Instances | GPU span | Far pass | Baseline span |
| --- | --- | --- | --- | --- |
| 01 ground | ~1130 | 8.3 ms | 1.24 ms at 1/3 | 7.2 ms |
| 03 ocean | | 9.0 ms | 1.27 ms at 1/3 | 5.1 ms |
| 05 among clouds | | 8.8 ms | 0.89 ms at 1/3 | 11.1 ms |
| 06 above clouds | | 8.4 ms | 0.87 ms at 1/3 | 3.3 ms |
| 07 high altitude | | 6.8 ms | 1.22 ms at 1/4 | 2.8 ms |
| 09 orbit | 0 | 1.6 ms | 1.70 ms at 1/4 | 0.5 ms |

In the game at Palm Coast (`IGOR_CLOUD_STATS=1`), the cloud GPU span was 2.1–4.0 ms with the far pass at 0.4–1.0 ms at 1/2, and population CPU time was about 1.2 ms. The far field was baked in 172–179 ms off the main thread.

`CLOUD_CASE=flight` captures 28 frames from 40 m to 11 000 km. The instance count falls from about 1130 to 0 between 26 km and 680 km, while the far field takes over without a visible pop.

## Reproduce

```bash
WGPU_BACKEND=vulkan IGOR_CLOUD_TIME_SCALE=0 CLOUD_SUN_SECONDS=0 \
  CLOUD_CAPTURE_SIZE=1600x900 CLOUD_CAPTURE_DIR=target/cloud-distribution \
  cargo test --release --locked --offline -p world-client \
    cloud_tree_planetary_sweep -- --ignored --nocapture
```

Add `CLOUD_CASE=flight` for the ground-to-orbit flight, or `IGOR_CLOUD_FAR=0` for the instances alone.

## Limitations

- At 1/4 resolution, the far field is soft compared with the instances.
- Statistical texels can read as a uniform grey wash where many sub-pixel clouds average out.
- Above the clouds, the far pass adds about 1 ms. When the march resolution changes, there can be a visible step.

## Morphology and edge comparison

The [game sweep](cloud-layer-transport.md#game-captures) compared the previous renderer at `f43268f` with the revised shapes, feather and far field. Both runs used Vulkan on an AMD Radeon RX 6750 XT at 1600×900, 50% cloud layer, 25% optics and a 1/3-scale far march. GPU values are means across the nine per-view, 30-frame medians. Geometry counts sum the submitted surface recipes and shell points.

| Sun | Cloud GPU span before → after | Shell GPU time before → after | Mean submitted geometry before → after |
| --- | ---: | ---: | ---: |
| Daytime | 6.63 → 6.31 ms | 2.48 → 2.33 ms | 0.981 → 0.983 million |
| Sunset | 6.71 → 6.37 ms | 2.55 → 2.36 ms | 1.136 → 1.141 million |

The daytime above-cloud pose rose from 8.41 to 9.00 ms as the changed shapes covered different parts of the view. Daytime ground fell from 8.96 to 7.89 ms, and the sunset among-cloud pose fell from 9.61 to 9.09 ms.
