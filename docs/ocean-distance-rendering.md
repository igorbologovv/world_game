# Experimental ocean distance renderer

The runtime ocean is procedural. It does not sample a normal map. The original filter used distance times pixel angle, which underestimates the surface footprint along grazing rays. Camera-centered sample rings and repeating swell group phases contributed to the visible interference. The previous high-altitude path colored submerged terrain triangles as water, so it inherited their depth and shoreline tessellation.

The distance renderer projects each pixel's two screen axes onto the water tangent plane. Each wave fades according to its change in phase across that footprint. The resolved waves retain their normal slopes, and the unresolved slopes contribute to the width of the specular lobe. World-anchored phase variations break up wave crossings without per-frame jitter. The existing surface and shading blend into the analytical response with distance. This blend starts later in shallows to retain shoreline waves, foam and refraction.

A stable ray–sphere intersection resolves sea level independently of terrain tessellation. The low-altitude resolve uses scene depth and the game's atmosphere lookup tables. Above 1.2 km, a single analytic draw writes sea-level depth before opaque rendering. The orbital terrain material resolves land depth against its interpolated spherical elevation so coarse mesh chords do not cut holes in low-lying land. It discards submerged terrain at this altitude. The existing sky pass applies aerial perspective to both surfaces.

## Launch at Palm Coast

```sh
git submodule update --init --recursive
WGPU_BACKEND=vulkan IGOR_CLOUD_TREE=1 IGOR_CLOUD_ANALYTIC=1 \
  cargo run --release --locked -p world-client -- --spawn palm-coast
```

Set `IGOR_OCEAN_DISTANCE=0` to select the original renderer and orbital terrain-water shading.

## Repeat the game comparison

The ignored test loads Palm Coast with the normal game plugins and fixed lighting. It writes matched screenshots and reports median Vulkan timestamps for the ocean prepare, ocean draw, main opaque and sky passes in milliseconds. Use `OCEAN_CASE` to select a viewpoint by name. The suite includes a 60 m per frame camera sequence at a fixed 1/60 s reference step.

```sh
WGPU_BACKEND=vulkan IGOR_CLOUD_TREE=1 IGOR_CLOUD_ANALYTIC=1 IGOR_CLOUD_TIME_SCALE=0 \
  IGOR_OCEAN_DISTANCE=0 OCEAN_CAPTURE_SIZE=1600x900 OCEAN_SUN_SECONDS=0 \
  OCEAN_CAPTURE_DIR=target/ocean-distance/baseline-day \
  cargo test --release --locked -p world-client ocean_distance_sweep -- --ignored --nocapture

WGPU_BACKEND=vulkan IGOR_CLOUD_TREE=1 IGOR_CLOUD_ANALYTIC=1 IGOR_CLOUD_TIME_SCALE=0 \
  IGOR_OCEAN_DISTANCE=1 OCEAN_CAPTURE_SIZE=1600x900 OCEAN_SUN_SECONDS=0 \
  OCEAN_CAPTURE_DIR=target/ocean-distance/analytic-day \
  cargo test --release --locked -p world-client ocean_distance_sweep -- --ignored --nocapture
```

Use `OCEAN_SUN_SECONDS=19000` and separate capture directories for sunset.

## Measured GPU time

The first matched daytime sweep ran at 1600×900 on an RX 6750 XT with Vulkan through RADV. These figures add the median ocean preparation and draw timings for each pose. The full sweep predates the final orbital land-depth correction and the final wave filter tuning.

| View | Original ocean (ms) | First analytic sweep (ms) |
| --- | ---: | ---: |
| Near water | 4.49 | 4.38 |
| Near shore | 4.80 | 4.70 |
| Elevated coast | 4.37 | 3.47 |
| Flight at 5 km | 1.11 | 0.43 |
| Flight at 11.9 km | 1.27 | 0.41 |

Above 12 km the original terrain material did the work in its opaque pass. Its dedicated ocean timer is absent at those poses. Comparisons at orbit include both opaque terrain and the ocean pass.

At 5,000 km altitude, the final targeted check measured 0.34 ms for ocean preparation and drawing plus 1.46 ms for opaque terrain. The same pose in the original sweep measured 3.00 ms for opaque terrain. These are pass timings, rather than total GPU frame times.

## Curved seam regression

Above the analytic handoff, the terrain shader used the near ray–sphere root even for fragments beyond the tangent point. That projected distant tile skirts in front of the ocean as bright arcs. The corrected depth preserves each land fragment's side of the tangent point. The orbital terrain shader also excludes radial skirt faces, which left dotted lines when rendered at mesh depth.

The local blend and its analytic endpoint now evaluate the same mean sea hit for depth, wave phase, normal filtering, roughness, and shading. The final resolved slopes fade into roughness before the planetary shortcut.

Set `OCEAN_CASE=seams OCEAN_CAPTURE_SIZE=1920x1008` in the capture command for the coastal and offshore regression views. Three alternating baseline and fixed runs at the 1.5 km coastal flight pose measured median ocean GPU time of 0.73 ms and 0.76 ms respectively. The sum of ocean and opaque pass times fell from 2.35 ms to 1.94 ms on the RX 6750 XT.
