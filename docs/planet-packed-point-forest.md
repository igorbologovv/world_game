# Experimental planetary packed point forest

This branch ports the standalone packed point forest and the persistent cache into the existing Igor / Bevy host integration. The point backend is enabled by default (`IGOR_POINT_FOREST=0` selects the old hybrid mesh renderer). It samples the actual planetary GLB and procedural models, builds XYZ8 + palette8 points and spatial LOD pages, and atomically writes each model to `.igor-cache/planet-packed/`. The cache is independent of shaders and player location. The standalone cache cannot be assumed compatible: the planet uses different asset normalization, source content and page limits.

Default density is 6 million points per unique model, configurable with `IGOR_DENSE_POINTS`. All catalog templates are prepared, and their pages are resident on the GPU; the total is much greater than the 16-model standalone demo. `IGOR_GPU_BUDGET_MIB=4096` is the default point backend budget (does not cover the rest of the game). For a smoke test, set `IGOR_DENSE_POINTS=100000`. For a higher-quality run, use 6000000. Point budget and LOD screen spacing are tunable with `IGOR_POINT_BUDGET` and `IGOR_FOREST_PIXEL_STEP`.

The compute pass collects visible streamed chunks into a shared view reference frame, projects the points with the host camera's clip matrix, animates foliage, builds two local sun-space point shadow maps, resolves colors and inferred normals/AO, and composites only occupied pixels into the existing reverse-Z attachments. Tree rendering uses no polygon tree proxies in point mode. The host retains terrain, water, existing terrain canopy beyond the streamed forest, atmosphere, and gameplay. The new shadow maps affect forest shading only; the host ground shadow system is not yet connected to them. The legacy Region/Canopy CPU preparation is retained for now to preserve fallback and streaming interfaces.

Run from repository root:

```sh
IGOR_POINT_FOREST=1 IGOR_DENSE_POINTS=6000000 IGOR_GPU_BUDGET_MIB=4096 cargo run --release -p world-client
```

The backend logs cache hits and its GPU static allocation. A cache/device/budget failure logs a warning and falls back to the old hybrid renderer. No compile or runtime validation of this experimental port has been performed in the remote editing environment. Verify shader creation and shared depth/lighting visually before treating it as production-ready.
