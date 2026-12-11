# Cloud-aware planetary sunlight

Every lit surface takes its sunlight from one shared field of the clouds' optical depth toward the sun. This covers terrain, the Colibri point forest and plants, the forest's ground shadows, Bevy vegetation (bark, foliage, ferns, ground cover), the Colibri ocean, and rivers, lakes and wetlands. Under a cloud the direct sun (diffuse and specular) loses the clouds' transmittance. Skylight loses only the share of the sky dome the clouds cover. The sunlight the clouds scatter down is added as a separate diffuse term. Lighting is not one shadow factor applied to everything.

`IGOR_CLOUD_LIGHTING=0` selects the previous renderer unchanged, with no field, no bake and the exact former lighting. The field needs the Cloud Tree (`IGOR_CLOUD_TREE=1`). Without it, surfaces light as before.

## Ownership: Colibri computes, Bevy consumes

Colibri (`vendor/igor-renderer`) owns the field and has no Bevy dependency:

- `cloud_tree::CloudSunlight` places the cascades (`SunlightFrame::around`), bakes the field, and owns its GPU textures. The textures are the map, the irradiance tiles, and a 6×1 host layout texture.
- `cloud_light` holds the placement (`CloudLightPlacement`), the per-frame layout (`CloudLightUniform`), and the evaluation in WGSL. `CLOUD_LIGHT_CORE_WGSL` has no bindings. `CLOUD_LIGHT_WGSL` is the same code bound to a renderer's globals.
- The point forest, plants, forest ground shadows and ocean evaluate the field themselves (`set_cloud_light`).

The Bevy crates are adapters:

- `world-core::cloud_light` is plain data: the placement, the render-space layout, and three image handles. The handles are reserved, and no Bevy image is allocated behind them.
- `world-terrain` (`clouds/tree/sunlight.rs`) feeds Colibri the camera, sun and every cloud in range, including clouds outside the view. In the render world it registers Colibri's textures as the `GpuImage`s of those handles and writes the frame's layout. It also registers `CLOUD_LIGHT_CORE_WGSL` as the WESL module `shaders/colibri_cloud_light`.
- `assets/shaders/cloud_sunlight.wesl` applies Colibri's result to Bevy PBR (`cloud_pbr_lighting`). Materials bind the handles once. Colibri rewrites the textures every frame, so materials are never modified per frame.

## Field

The field covers two nested sun-space cascades of 1024² texels: a near cascade of 24 km half side, or 2.5 times the camera altitude in powers of two, and a far cascade eight times larger. The centres are snapped to texels in absolute planet coordinates. The field therefore stays fixed while the camera moves, while the floating origin recentres, and when the clouds' LOD changes. Its orientation follows the sun.

Each map texel stores the optical depth τ of the whole sun ray and the opacity-weighted first and second moments of where along the ray it lies. A receiver keeps the part of τ between itself and the sun, so mountains and aircraft above a cloud deck stay sunlit. The clouds are the ellipsoid casters of the Cloud Tree's neighbour shadows (`shadows.rs`): each prototype's root and two largest billows, with the volume model's extinction. They are integrated analytically per texel and calibrated to the full density field's mass. The ignored test `ellipsoid_columns_match_the_density_field` measures a mass ratio of 0.95 to 1.03.

Each 16×16-texel tile is reduced to an irradiance texel. It holds the diffuse sky transmission, the fraction of the horizontal sun irradiance the clouds scatter down (two-stream, g = 0.85), the mean direct transmittance and the vertical optical depth. Receivers gather the tiles over the footprint of a 45° cone, 2 km above themselves. That cone holds half of the cosine-weighted sky, so an isolated cumulus removes only its share of the skylight.

Bevy's atmosphere provides the sky irradiance (its environment map light, scaled by the sky transmission) and the colour of the sun above the clouds (its transmittance LUT, also used for the scattered term).

## Bevy specifics

- Bevy orders directional lights with shadow maps last, after the moons. The adapter finds the sun by matching the field's sun direction.
- `PbrInput.directional_shadow_factor` is applied only to shadow-receiving meshes of a light with shadow maps. The terrain (`pbr_input_new()`), ferns and ground cover do not qualify. For those meshes `cloud_pbr_lighting` removes (1 − T) of Bevy's own `directional_light` term for the sun, specular included.

## Diagnostics

| Variable | Default | Meaning |
| --- | --- | --- |
| `IGOR_CLOUD_LIGHTING` | `1` | `0`: previous renderer, no field |
| `IGOR_CLOUD_LIGHT_RES` | `1024` | texels per cascade side |
| `IGOR_CLOUD_LIGHT_NEAR_KM` | `24` | finest cascade half side on the ground, km |
| `IGOR_CLOUD_LIGHT_DEBUG` | `0` | `1`: terrain shows direct transmittance (red), sky transmission (green), 4× scattered fraction (blue); `2`: terrain without any direct sun |
| `IGOR_CLOUD_STATS` | `0` | `1` logs `Cloud sunlight:` casters, bake CPU and GPU time |

## Validation

The captures and timings below come from the planetary sweep with frozen weather (`IGOR_CLOUD_TIME_SCALE=0`). The same poses ran with `IGOR_CLOUD_LIGHTING=1` and `0`. Cases `10-top-down` and `woodland` were added for lighting.

```bash
WGPU_BACKEND=vulkan IGOR_CLOUD_TREE=1 IGOR_CLOUD_TIME_SCALE=0 IGOR_CLOUD_STATS=1 \
  IGOR_CLOUD_LIGHTING=1 IGOR_CLOUD_COVERAGE=0.5 CLOUD_CASE=woodland \
  CLOUD_CAPTURE_DIR=target/cloud-light/woodland \
  cargo test --release --locked --offline -p world-client cloud_tree_planetary_sweep -- --ignored --nocapture
```

AMD Radeon RX 6750 XT, Vulkan RADV, 1280×720, release build. Coverage is set with `IGOR_CLOUD_COVERAGE`; Palm Coast's regional weather dominates it, so the woodland is the scattered and dense case.

| Scene | Casters (ellipsoids) | Bake GPU | Bake CPU | Caster collection CPU | Visible change (on − off) |
| --- | ---: | ---: | ---: | ---: | --- |
| Clear (`-0.5`), all poses | 200–340 | 0.11–0.16 ms | 0.16–0.20 ms | 0.15–0.21 ms | none (0% of pixels > 8/255) |
| Scattered, Palm Coast ground | 5,049 | 0.15 ms | 0.78 ms | 0.79 ms | cloud shadows on 8% of pixels |
| Scattered, 34 km | 4,209 | 0.28 ms | 0.68 ms | 0.66 ms | land shadows, 1% of pixels |
| Dense woodland, 1.7 km | 6,939 | 0.29 ms | — | — | 11% of pixels, mean −3.4 |
| Dense woodland, ground under trees | 6,915 | 0.06 ms | — | — | 6% of pixels |

Bevy per-pass GPU time with lighting on and off, dense coverage:

| Pose | Main opaque pass off → on | Ocean prepare off → on |
| --- | ---: | ---: |
| Ground | 1.038 → 1.338 ms | 0.508 → 0.507 ms |
| Top-down, 12 km | 0.356 → 0.468 ms | 0.002 → 0.002 ms |

Shared environmental cloud lighting therefore adds 0.3 to 0.6 ms of GPU time: the bake plus the per-pixel evaluation. It also adds about 1.6 ms of CPU time per frame with 5,000 to 7,000 caster ellipsoids, split between caster collection over the whole population and the bake's caster build and tile binning. In the unpipelined test harness the whole frame grew by 1 to 4 ms of wall time with clouds present, which includes that CPU work.

Validated:

- **Clear sky:** no change.
- **Scattered and dense cumulus:** shadows on terrain, ground cover and trees.
- **Isolated clouds:** an isolated cloud removes only its share of the sky dome, so shadowed ground stays lit by skylight and the light the clouds scatter down.
- **Moving weather:** the shadows move and evolve continuously with their clouds. Frozen weather at 0, 60 and 120 s shows the same shadow drifting and growing.
- **Sunset (6°):** long shadows. Most of the land falls into cloud shadow, and the remaining sun is reddened by the atmosphere.
- **High altitude:** at 34 km the shadows on the land under the clouds remain consistent.
- **Above the clouds:** receivers above a deck keep their sun.

`IGOR_CLOUD_LIGHT_DEBUG=2` darkens the whole terrain to skylight only, which proves the direct-sun path is live.

## Limits

- Only instanced clouds cast. The continuous far cloud field does not cast yet, so beyond the instance range the sun is unobstructed.
- Shadows are softer than the clouds' own edges: the casters are the three-ellipsoid approximation, at a map resolution of 47 m per texel near the camera.
- Shadows look dark and blue because the scene's skylight (Bevy's atmosphere environment map) is weak compared with the sun. The baseline sets that balance, and this work leaves it unchanged.
- Ocean reflections still show the clear sky (out of scope). Under clouds the water only loses its sun glint, its sunlit foam and part of the light its body scatters.
