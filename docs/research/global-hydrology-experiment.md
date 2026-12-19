# Global terrain-driven hydrology

Planetary drainage on the native legacy terrain, without carving, river
centerlines or any terrain modification. Code:
`vendor/igor-renderer/src/planet_generation/hydrology/global.rs` (with
`global/balance.rs`, `global/cache.rs`, `global/tests.rs`).

## Launch

```sh
cargo run --release -p world-client -- --planet geography --seed 42 \
    --terrain-deformation legacy --hydrology global \
    --view regional --latitude-deg 44.759469 --longitude-deg 140.132351
```

The first launch builds the climate and the graph (about 40 s) and writes
`.igor-cache/global-hydrology/<namespace>-global-hydrology-v1-r1024.bin`
(122 MB). Later launches load it in about a second. Lakes are drawn as flat
sheets at their steady stage, clipped by the terrain. Add
`--erosion-iterations 20 --erosion-time-scale 40` to keep the regional
erosion experiment on top; the global graph is built from the native terrain
before erosion is attached.

## Model

1. **Grid and terrain.** The existing `DrainageGrid` (1024 × 2048
   latitude/longitude cells, about 10.4 km), sampled with
   `Planet::sample_terrain` at a one-cell footprint. The 16 m coastal
   baseline decides ocean membership, as in `DrainageGraph`. Cells wrap at
   the antimeridian, and each pole is a connected ring of cells.
2. **Directions and depressions.** Steepest descent on the shared terrain
   triangulation, with flats resolved toward their exits. The depression
   join tree (`TerrainDepressions`) gives the pits, their catchments, the
   nested basins merging at natural saddles, and the terrain edge of each
   spill.
3. **Climate.** In every land cell, the climate model's periodic
   snow–soil–groundwater bucket runs on interpolated monthly precipitation,
   PET and soil parameters, with temperature lapsed to the cell's own
   elevation. This gives snowfall, snowpack, melt, infiltration, recharge,
   baseflow, AET and runoff (quickflow + baseflow + glacier discharge). Open
   water evaporates at `max(1.15 PET, P − R)`.
4. **Lakes: steady fill–spill–merge.** Each bowl fills until open-water
   losses balance its supply or it reaches its sill.
   - A full bowl overflows into its sibling's catchment.
   - Two full siblings merge into their parent bowl.
   - A root bowl overflows into the sea or into an earlier sea-merged
     tree.
   - A bowl whose evaporation wins stays terminal (endorheic). Nothing
     forces a closed basin to drain.

   Lake stage, area and volume come from the bowl's hypsometry, with exactly
   one partly wet cell.
5. **Routing.** Dry cells follow steepest descent. Lake cells follow a tree
   toward the outlet (or toward the floor, if the lake is terminal). Cells
   of the lake's own catchment that lie exactly at its stage join the lake
   dry, so the lake stays connected across tied elevations. Each lake is
   one node of the routing graph. Discharge, contributing area, monthly
   regime (lakes regulate outflow to its annual mean), catchments and lake
   links accumulate in topological order.
6. **Boundary conditions.** `GlobalHydrology::region_boundary(centre,
   half_side)` returns the following for a square region:
   - inflows across the boundary, with annual and monthly discharge,
     contributing area and upstream water surface;
   - outflows, with their downstream condition (ocean, land surface, lake
     stage, or a terminal sink inside the region);
   - lakes the boundary cuts, which act as fixed-stage conditions;
   - local runoff.

## Validation

`GlobalHydrology::validate` runs on every build and in the tests. It checks:
- receivers are terrain neighbours, and the routing is acyclic (Kahn order
  over cells and lakes);
- every route ends at the ocean or a terminal lake floor;
- the water surface never rises downstream;
- each spill equals the hierarchy's spill and the actual terrain crossing
  `max(h_inside, h_outside)`;
- an overflowing lake's stage equals its spill and its outlet routes over
  that edge;
- every lake is contained by terrain at its stage;
- accumulation is exact, and the routed lake balances equal the
  fill–spill–merge solution;
- terminal lakes balance, and global water closes.

The cache uses the climate's checksummed section format, keyed by planet
namespace, grid, climate version and configuration. It is written
atomically and rebuilt on any mismatch.

Tests:
- 9 unit tests: arid and humid bowls, nested basins, a lake cascade, the
  antimeridian, random terrains, cache determinism and corruption, and
  region boundaries.
- Ignored `seed_42_legacy_planet_routes_and_caches`, which builds the whole
  planet, validates it, compares against fresh terrain samples and reloads
  twice byte-identically.
- Ignored app test `global_hydrology_render`.

## Seed 42 (legacy)

| | |
|---|---|
| Build (climate / terrain / buckets / routing) | 37 s (33 / 0.3 / 3.2 / ~1) |
| Land cells, depression nodes | 592,289; 10,281 |
| Lakes: overflowing / terminal / dry sinks | 3,976 / 902 / 180 |
| Catchments: ocean / endorheic | 20,871 / 1,082 |
| Land draining to ocean / endorheic | 58 % / 42 % |
| Largest ocean discharge; largest basin | 15,022 m³/s; 1.32 M km² |
| Precipitation / snowfall / snowmelt (m³/s) | 1,160,167 / 784,953 / 101,920 |
| AET / infiltration / recharge (m³/s) | 187,769 / 477,134 / 91,670 |
| Runoff, of which glacier discharge (m³/s) | 972,396; 683,031 |
| Lake precipitation / evaporation (m³/s) | 135,628 / 132,211 |
| To ocean (m³/s); closure | 869,173; 3.7 × 10⁻¹⁰ m³/s |
| Lake area / volume | 8.4 M km² (18 % of land); 6.5 × 10¹⁵ m³ |

## What the numbers say about the terrain

- **High land.** Mean land elevation is 3.55 km, and 63 % of land lies above
  3 km. At the cell's own elevation most precipitation falls as snow, and
  the climate bucket turns snowpack above 2,000 mm into glacier discharge,
  so 70 % of runoff is glacier ice (counted as water reaching the network).
- **Endorheic basins.** 54 % of the endorheic area drains into the native
  closed basins that legacy mode keeps at −4,000 m, mostly in deserts
  (precipitation 10–140 mm/yr, open-water evaporation 600–1,600 mm/yr).
- **Lakes.** Noise terrain has never been eroded, so closed depressions are
  everywhere. In humid regions they fill to their sills; some are several
  kilometres deep. This is the steady state. The time to fill them is not
  modelled.

## Limitations

- Coarse grid: 10.4 km cells. Lake sheets use the cell's membership, so
  some shorelines show cell steps where the fine terrain lies below the
  stage outside the coarse lake.
- No groundwater routing between cells: recharge returns as baseflow in the
  same cell. No lake-bed seepage.
- Steady annual lake balance. Monthly discharge is the upstream monthly
  runoff, with lakes releasing their annual mean.
- PET is the climate cell's land value; only temperature (snow and melt) is
  lapsed to the hydrology cell's elevation.
- Flow does not cross a pole directly; it goes around the polar ring.
