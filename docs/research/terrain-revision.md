# Revised terrain: phase record

Implementation of the fixes in
[terrain-hydrology-diagnosis.md](terrain-hydrology-diagnosis.md), as a new
terrain mode, `--terrain-deformation revised`. The `legacy` mode and every
other mode are unchanged and remain available for comparison.

All metrics come from `GlobalHydrology::terrain_metrics` on the seed-42
global hydrology: 1024 × 2048 cells, about 10.4 km. Reproduce them with:

```sh
cd vendor/igor-renderer
IGOR_METRICS_TERRAIN=revised cargo test --release --lib seed_42_terrain_metrics -- --ignored --nocapture
```

Definitions:
- **Elevation** values are percentiles of land area.
- **Prominence** is a summit's height above the highest col that connects it
  to higher ground.
- **Depression capacity** is the land that would be under water if every
  closed depression were filled to its spill.
- **Lakes** come from the climate-driven fill–spill–merge balance.

## Metrics by phase

| | Legacy | Phase 1 |
|---|---|---|
| Elevation p5 / p25 / p50 / p75 / p95 (m) | −1,204 / 1,709 / 3,997 / 5,216 / 7,575 | −1,204 / 474 / 1,237 / 2,232 / 4,310 |
| Land above 3 km | 64 % | 14 % |
| Local relief over 50 km, p50 / p90 (m) | 1,994 / 4,247 | 1,242 / 3,267 |
| Summits ≥ 300 m / ≥ 1 km prominence | 3,867 / 1,190 | 3,427 / 1,020 |
| Median prominence (m) | 671 | 654 |
| Depression capacity (share of land, volume) | 29.2 %, 2.19 × 10¹⁶ m³ | 36.0 %, 1.71 × 10¹⁶ m³ |
| Lakes (share of land, volume) | 17.8 %, 6.5 × 10¹⁵ m³ | 21.5 %, 7.6 × 10¹⁵ m³ |
| Lakes overflowing / terminal | 3,976 / 902 | 3,134 / 1,016 |
| Land draining to the ocean | 58 % | 51 % |
| Ocean catchments > 10⁵ km² | 33 | 39 |
| Largest ocean discharge (m³/s) | 15,022 | 51,404 |
| Cells with Q ≥ 100 m³/s inside lakes | 82 % | 90 % |
| Runoff / precipitation | 0.84 | 0.59 |
| Snow share of precipitation | 0.68 | 0.21 |
| Glacier share of runoff | 0.70 | 0.21 |

## Phase 1: continental baseline

**Change.** The legacy bake reads a `shore` value. It now receives the
geography's *unclamped* margin, mapped by quantile matching onto the land
distribution of the original world_game `shore`:

```
shore = F_orig⁻¹(F_new(margin))
```

- `F_new` is the area-weighted land CDF of the unclamped margin on the
  geography lattice.
- `F_orig` is the land CDF of the original continental noise, sampled on a
  Fibonacci sphere: median 0.105, 90th percentile 0.26.

The map is monotone and gives `shore = 0` at every coastline, so the
geography, coastlines and marine domain are unchanged. Interiors keep rising
wherever the uplift field rises, instead of saturating at the clamp. Code:
`vendor/igor-renderer/src/planet_generation/multiscale/legacy/revised.rs`.

**Effect.**
- Median land elevation falls from 4.0 km to 1.24 km. The original bake
  gives 0.66 km; the rest is the unchanged detail relief.
- The mountain gate is fully open on 7 % of land instead of 80 %.
- With warmer, lower land, snow falls from 68 % to 21 % of precipitation
  and glacier discharge from 70 % to 21 % of runoff.
- Prominence is essentially preserved (median 654 m against 671 m).

**As the diagnosis predicted, depression capacity rises** from 29 % to 36 %.
Scaling the bake down weakens the only drainage-guiding gradient against the
unchanged noise bands, so lakes grow from 17.8 % to 21.5 % of land. Phases
2–4 address the topology.
