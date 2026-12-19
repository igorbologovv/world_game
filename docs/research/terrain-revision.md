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
IGOR_METRICS_TERRAIN=revised cargo test --release --lib seed_42_terrain_closure -- --ignored --nocapture
```

The second test needs no climate. It measures ground-level closure: the
depressed share of twelve 120 km land windows sampled at 2.6 km and
0.65 km, with each window's boundary treated as its outlet.

Definitions:
- **Elevation** values are percentiles of land area.
- **Prominence** is a summit's height above the highest col that connects it
  to higher ground.
- **Depression capacity** is the land that would be under water if every
  closed depression were filled to its spill.
- **Lakes** come from the climate-driven fill–spill–merge balance.

## Metrics by phase

| | Legacy | Phase 1 | Phase 2 | Phase 3 |
|---|---|---|---|---|
| Elevation p5 / p25 / p50 / p75 / p95 (m) | −1,204 / 1,709 / 3,997 / 5,216 / 7,575 | −1,204 / 474 / 1,237 / 2,232 / 4,310 | −344 / 474 / 1,237 / 2,232 / 4,310 | −344 / 432 / 1,192 / 2,209 / 4,405 |
| Land above 3 km | 64 % | 14 % | 14 % | 14 % |
| Local relief over 50 km, p50 / p90 (m) | 1,994 / 4,247 | 1,242 / 3,267 | 1,129 / 3,174 | 1,400 / 3,662 |
| Summits ≥ 300 m / ≥ 1 km prominence | 3,867 / 1,190 | 3,427 / 1,020 | 3,405 / 1,012 | 4,264 / 1,674 |
| Median prominence (m) | 671 | 654 | 654 | 781 |
| Depression capacity (share of land, volume) | 29.2 %, 2.19 × 10¹⁶ m³ | 36.0 %, 1.71 × 10¹⁶ m³ | 36.0 %, 1.12 × 10¹⁶ m³ | 33.5 %, 9.6 × 10¹⁵ m³ |
| Lakes (share of land, volume) | 17.8 %, 6.5 × 10¹⁵ m³ | 21.5 %, 7.6 × 10¹⁵ m³ | 21.3 %, 4.8 × 10¹⁵ m³ | 21.2 %, 4.6 × 10¹⁵ m³ |
| Lakes overflowing / terminal | 3,976 / 902 | 3,134 / 1,016 | 3,144 / 1,013 | 4,455 / 1,278 |
| Land draining to the ocean | 58 % | 51 % | 51 % | 50 % |
| Ocean catchments > 10⁵ km² | 33 | 39 | 39 | 35 |
| Largest ocean discharge (m³/s) | 15,022 | 51,404 | 48,494 | 44,787 |
| Cells with Q ≥ 100 m³/s inside lakes | 82 % | 90 % | 90 % | 90 % |
| Runoff / precipitation | 0.84 | 0.59 | 0.60 | 0.60 |
| Snow share of precipitation | 0.68 | 0.21 | 0.21 | 0.21 |
| Glacier share of runoff | 0.70 | 0.21 | 0.21 | 0.22 |
| Ground-level closure, 120 km windows at 2.6 km / 0.65 km | 13.4 / 23.0 % | — | 19.3 / 29.1 % | 15.5 / 23.6 % |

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

## Phase 2: closed basin floors

**Change.** The geography's 166 closed basins (3.9 Mkm²) previously kept
their native oceanic bed, down to −4 km. They now get a floor from their
geological setting. Each basin's rim is the sea-level contour of the uplift
field, where the land bake also meets 0 m, so the surface is continuous.

The depth blends two end members according to the basin's deepest uplift
deficit `δ_max`:
- **Continental sag basin:** `D_sag = 60 m · (A / 10⁴ km²)^0.35`, giving
  60 m at 10⁴ km² and 300 m at 10⁶ km².
- **Trapped, sediment-loaded oceanic basin:** 1 km deep, comparable to the
  South Caspian, used where the deficit reaches oceanic depth (14 basins
  have `δ_max > 1`).

Depth formula:

```
D = D_sag + (1 km − D_sag) · ease((δ_max − 0.5) / 0.8)
z = −D · ease(min(1, δ / (0.5 δ_max)))
```

The floor is flat across the inner basin, as sediment infill makes it. The
original lowland detail is added on top: dunes, coastal hills and biome
relief evaluated at a 12 m base.

**What is unchanged.**
- Nothing is connected to the ocean, and the marine domain is unchanged.
- The basins stay closed. The hydrology decides whether each holds an
  inland sea, a terminal lake or a dry pan.
- The ocean-drained share (51 %) and the depression area (36 %) are
  unchanged.

**Effect.**
- Depression volume falls by 35 %, from 1.71 to 1.12 × 10¹⁶ m³.
- Lake volume falls from 7.6 to 4.8 × 10¹⁵ m³.
- The 5th-percentile land elevation moves from −1,204 m to −344 m. No dry
  floor lies below −1 km.

## Phase 3: ridge topology

**Diagnosis.** A ridged band `r = (1 − |n|)^k` reaches its maximum
everywhere on the zero set {n = 0}. Its crests therefore have constant height
and no cols, and every same-sign cluster of `n` is a closed cell rimmed at
full amplitude.

**Changes.** All of them apply to the revised mode only, in
`revised.rs` and `legacy.rs` `relief`.

1. **Crests and passes.** The 58 km mountain ridge, the 9 km spurs and the
   2.8 km crags are multiplied by two independent fields:

   ```
   r' = r · c · (1 − p) / (E[c] · (1 − E[p]))
   ```

   - `c ∈ [0.55, 1]` is a crest-height field on a lattice 2.5× coarser.
   - `p = smoothstep(0.25, 0.65, m)` is a pass field on a lattice 0.55× the
     ridge's. It cuts saddles down to the valley floor.

   The normalization keeps the band's expected relief. Mountain mass moves
   into higher crests (up to 1.6×) and deep passes; it is not reduced
   overall. An unnormalized first attempt lowered median elevation by
   230 m and was discarded as amplitude reduction. Each factor fades to its
   mean beyond the sampling footprint, so the expected relief is the same at
   every LOD.
2. **Connected valleys.** The broad 91 km "valleys" and 21 km foothills
   were signed noise, whose lows are isolated basins at the negative
   lattice extrema. Both are now inverted, centred ridges `−1.6·(r − E[r])`.
   Their lows follow the noise's zero set as connected valley systems, and
   their highs are isolated interfluves. Of the variants tried, this one
   closed the least area at grid scale.
3. **Ravines.** The `ravines` band was a positive ridge. It is now the
   negated, centred ridge `−(r − E[r])`: V-shaped incisions with no change
   in mean elevation.

**Effect.**
- Ground-level closure at 0.65 km falls from 29.1 % to 23.6 %.
- At grid scale, depression capacity falls from 36.0 % to 33.5 % and
  volume from 11.2 to 9.6 × 10¹⁵ m³.
- Mountains become *more* prominent: summits of at least 300 m rise from
  3,405 to 4,264, median prominence from 654 m to 781 m, and local relief
  p90 from 3.2 km to 3.7 km.

**Limit.** Lake coverage is unchanged (21 %). In humid climates every
closed bowl fills to its sill whatever its depth. Noise shaping alone cannot
integrate drainage: denser passes reduced volume but not area. This confirms
the diagnosis that physical landscape evolution (Phase 4) is required.
