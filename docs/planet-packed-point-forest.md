# Planetary forest with the 60-million-point Igor cache

Set `IGOR_PACKED_60M=1` to use the 16 existing `IGP00001` files from
`Igor_renderer/.igor-cache/packed/v1-b13f14fbf0eab8bc-n60000000-p8388608-b65535`.
The cache numbers follow the standalone loader's sorted LOD0 paths. The game
checks each file against its recorded BLAKE3 digest before loading the
corresponding source mesh for its bounds and scale.

The canonical placement pass keeps sites assigned to those 16 models. The
remaining sites are skipped in the detailed forest, terrain canopy and orbital
canopy. Each instance shares its model's cached pages. The existing screen-space
LOD selection, planetary transforms, lighting and sun-space forest shadows still
run on those instances.

The original 288 pages include 960 million full-detail points plus coarser LODs.
They are uploaded once and remain resident. The packed renderer budgets 6,144
MiB by default on this branch. The model payload and sun maps use about 4,971
MiB, leaving space inside the budget for the renderer's frame targets and jobs.
The rest of the game uses the remaining GPU memory separately.

Run from the game repository root. The default configuration uses the PROC4 tree library.

```sh
IGOR_PACKED_60M=1 cargo run --release -p world-client -- --spawn palm-coast
```

The default path is under `$HOME/Igor_renderer`. Set `IGOR_PACKED_60M_CACHE` to
the exact cache directory if it is elsewhere. `IGOR_GPU_BUDGET_MIB` overrides
the renderer allocation budget, while `IGOR_POINT_BUDGET` and
`IGOR_FOREST_PIXEL_STEP` control per-frame point selection. Cache and upload
errors are reported in the game log and leave the detailed forest unavailable.

The GPU smoke test uses a close Palm Coast camera and checks that the finest
LOD is selected. It captures the rendered palm and tests the shared depth
attachment with an opaque foreground mesh.

```sh
IGOR_PACKED_60M=1 IGOR_NATIVE_VIEW=0 cargo test --release -p world-client packed_60m_close_palm -- --ignored --nocapture
```
