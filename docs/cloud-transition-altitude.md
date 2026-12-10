# Cloud surface transition and base altitude

`IGOR_CLOUD_TREE=1` selects the Cloud Tree population. The game defaults to its single-pixel recipe surface, hierarchical self-shadowing, multiple scattering and half-resolution rendering. Set `IGOR_CLOUD_SET=transition=0` to compare the original recipe surface at the same placements and lighting.

## Surface transition

The octree generates translucent points at six decreasing density strata outside the existing surface. Each stratum contributes its density integrated over an estimated thickness. A stable per-cell offset varies where the point samples its stratum, and distant levels combine strata to carry the optical depth with fewer points. The existing surface recipes and underlying density geometry are retained. The band stores exterior samples only.

The renderer accumulates radiance and optical depth on each side of the nearest core surface. The projected edge of the core fades into the band before the depth-aware upsample, so overlapping interior billows keep their coverage. The band and surface use the same local sun and cached hierarchical lighting. In the half-resolution path, both sides of the band respect the terrain depth in the low-resolution footprint and at the final full-resolution pixel.

## Base altitude

The existing regional weather model still supplies the nominal cloud base, including its dependence on coverage and convection. The existing archetype offsets produce variation around that base. Ordinary cumulus targets 1–2 km above flat terrain.

Placement uses the exact generated prototype and its instance scale. Local up points away from the planet, and the cloud anchor is computed from the lowest radial point of its scaled density bounds. A terrain estimate encloses the swept footprint for the cloud's lifetime. It bounds heightmap interpolation and face seams, procedural relief, raised river banks and construction pads. Clouds rise where necessary to leave at least 350 m above that envelope. The bound is cached per cloud lifetime and refreshed after terrain edits. A cloud can rise above the flat-ground target in mountainous areas.

## Reproduce the in-game test

Run the game at Palm Coast with diagnostics enabled.

```bash
IGOR_CLOUD_TREE=1 IGOR_CLOUD_STATS=1 WGPU_BACKEND=vulkan \
  cargo run --release --locked --offline -p world-client -- --spawn palm-coast
```

Capture matched views from ground level to orbit and save cloud GPU timings and base clearances.

```bash
for transition in 0 1; do
  WGPU_BACKEND=vulkan IGOR_CLOUD_TIME_SCALE=0 CLOUD_SUN_SECONDS=0 \
    CLOUD_CAPTURE_SIZE=1600x900 CLOUD_CAPTURE_DIR="target/cloud-transition-altitude/transition-$transition" \
    IGOR_CLOUD_SET="transition=$transition" cargo test --release --locked --offline \
      -p world-client cloud_tree_planetary_sweep -- --ignored --nocapture
done
```

Set `CLOUD_CASE=05-among-clouds CLOUD_SUN_STEP=12` to also exercise the lighting caches as the sun moves.
