# Point-only tree library experiment

This experiment preserves the exact authored tree catalog and existing biome placements.
Stock models retain their existing persistent packed cache. All generated library GLBs
are converted to packed pages in memory by the existing stratified sampler, with
the same palette, spatial blocks and nested LOD builder. No per-library-model .igp
file is written. This is not yet shared branch/crown geometry or a reduction in
the number of unique point templates; library sampling is repeated each launch.

Run from the repository root:

```sh
IGOR_POINT_FOREST=1 IGOR_DENSE_POINTS=6000000 IGOR_LIBRARY_DENSE_POINTS=1000000 cargo run --release -p world-client
```

The independent library density defaults to min(IGOR_DENSE_POINTS, 1000000).
Increase it for close-up quality if memory allows; the GPU budget checks the
actual combined packed payload. Transient pages also remain resident in CPU
memory for the lifetime of the loaded models. An unavailable point renderer
does not silently fall back to mesh rendering. IGOR_POINT_FOREST=0 explicitly
selects the old mesh baseline. Missing/invalid library GLBs are reported rather
than replaced with a stock species. No change to biome selection or tree placements.

Suggested checks: cargo test -p igor_renderer (or its manifest path), cargo check
-p world-client; compare catalog silhouettes, snow, alpha foliage and wind at
near/mid/far distances, verify cache directory gains only stock entries, inspect
GPU memory and frame times. Full component reuse needs a new authored skeleton
recipe export and a compatible point instancing/material pipeline.
