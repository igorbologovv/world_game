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
# Phase 4 onward: evolve the landscape first (cached after the first run)
IGOR_METRICS_EVOLUTION=1 cargo test --release --lib seed_42_terrain_metrics -- --ignored --nocapture
IGOR_METRICS_EVOLUTION=1 cargo test --release --lib seed_42_terrain_closure -- --ignored --nocapture
# Phase 6: the river network of the evolved planet
cargo test --release --lib seed_42_global_rivers -- --ignored --nocapture
```

The second test needs no climate. It measures ground-level closure: the
depressed share of twelve 120 km land windows sampled at 2.6 km and
0.65 km, with each window's boundary treated as its outlet. Windows are
chosen on the native terrain, so every variant measures the same windows.

Definitions:
- **Elevation** values are percentiles of land area.
- **Prominence** is a summit's height above the highest col that connects it
  to higher ground.
- **Depression capacity** is the land that would be under water if every
  closed depression were filled to its spill.
- **Lakes** come from the climate-driven fill–spill–merge balance.

## Metrics by phase

| | Legacy | Phase 1 | Phase 2 | Phase 3 | Phase 4 | Phase 5 |
|---|---|---|---|---|---|---|
| Elevation p5 / p25 / p50 / p75 / p95 (m) | −1,204 / 1,709 / 3,997 / 5,216 / 7,575 | −1,204 / 474 / 1,237 / 2,232 / 4,310 | −344 / 474 / 1,237 / 2,232 / 4,310 | −344 / 432 / 1,192 / 2,209 / 4,405 | −221 / 518 / 1,189 / 2,162 / 4,102 | −310 / 500 / 1,164 / 2,149 / 4,284 |
| Land above 3 km | 64 % | 14 % | 14 % | 14 % | 13 % | 13 % |
| Local relief over 50 km, p50 / p90 (m) | 1,994 / 4,247 | 1,242 / 3,267 | 1,129 / 3,174 | 1,400 / 3,662 | 1,222 / 3,031 | 1,248 / 3,469 |
| Summits ≥ 300 m / ≥ 1 km prominence | 3,867 / 1,190 | 3,427 / 1,020 | 3,405 / 1,012 | 4,264 / 1,674 | 3,851 / 1,387 | 4,146 / 1,648 |
| Median prominence (m) | 671 | 654 | 654 | 781 | 736 | 797 |
| Depression capacity (share of land, volume) | 29.2 %, 2.19 × 10¹⁶ m³ | 36.0 %, 1.71 × 10¹⁶ m³ | 36.0 %, 1.12 × 10¹⁶ m³ | 33.5 %, 9.6 × 10¹⁵ m³ | 24.6 %, 6.7 × 10¹⁵ m³ | 27.2 %, 7.6 × 10¹⁵ m³ |
| Lakes (share of land, volume) | 17.8 %, 6.5 × 10¹⁵ m³ | 21.5 %, 7.6 × 10¹⁵ m³ | 21.3 %, 4.8 × 10¹⁵ m³ | 21.2 %, 4.6 × 10¹⁵ m³ | 13.1 %, 2.2 × 10¹⁵ m³ | 11.8 %, 2.1 × 10¹⁵ m³ |
| Lakes overflowing / terminal | 3,976 / 902 | 3,134 / 1,016 | 3,144 / 1,013 | 4,455 / 1,278 | 1,774 / 954 | 1,954 / 1,155 |
| Land draining to the ocean | 58 % | 51 % | 51 % | 50 % | 56 % | 48 % |
| Ocean catchments > 10⁵ km² | 33 | 39 | 39 | 35 | 42 | 34 |
| Largest ocean discharge (m³/s) | 15,022 | 51,404 | 48,494 | 44,787 | 59,066 | 54,603 |
| Cells with Q ≥ 100 m³/s inside lakes | 82 % | 90 % | 90 % | 90 % | 73 % | 71 % |
| Runoff / precipitation | 0.84 | 0.59 | 0.60 | 0.60 | 0.58 | 0.58 |
| Snow share of precipitation | 0.68 | 0.21 | 0.21 | 0.21 | 0.18 | 0.19 |
| Glacier share of runoff | 0.70 | 0.21 | 0.21 | 0.22 | 0.16 | 0.19 |
| Ground-level closure, 120 km windows at 2.6 km / 0.65 km | 13.4 / 23.0 % | — | 19.3 / 29.1 % | 15.5 / 23.6 % | 17.3 / 24.8 % | 17.7 / 25.5 % |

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

## Phase 4: landscape evolution

**Change.** `LandscapeEvolution`, in
`vendor/igor-renderer/src/planet_generation/hydrology/global/evolution.rs`,
evolves the revised terrain on the global drainage grid. The client enables
it with `--landscape-evolution on`, which requires `revised` terrain. The
default configuration runs 2 Myr in 40 steps.

Each step does the following:
1. **Re-route.** Route the current terrain with the global hydrology itself:
   climate-driven runoff, fill–spill–merge lakes, receivers and discharge.
   The climate buckets are refreshed every 5 steps, because temperature is
   lapsed to the evolving elevation.
2. **Incise.** Apply stream power `∂h/∂t = −K Q^½ S`, solved implicitly
   downstream-first, so it is unconditionally stable.
   - `K` varies over one order of magnitude with the geological erosion
     resistance.
   - Base level is sea level for coastal cells and the water surface for
     cells draining into a lake. Inundated cells do not incise.
   - An overflowing lake's outlet carries the lake outflow, so natural sills
     erode. Terminal lakes have no outflow and stay closed.
3. **Transport sediment.** Route sediment upstream-first.
   - Channels carry at most `K_t Q S Δt` and deposit the excess.
   - Lakes trap sediment up to their water surface.
   - Sediment that reaches a closed floor fills, spills and merges through
     the depression hierarchy, like water: each bowl fills to its spill, the
     excess passes to the merged parent bowl, and only a full root sends it
     on toward the sea.
4. **Relax hillslopes.** Apply linear diffusion, then relax slopes above
   0.6 (gravitational failure). Both conserve volume.
5. **Isostasy.** Rebound by `−(ρc/ρm)` times the load change smoothed over
   120 km.

Every step checks the sediment budget: the land volume change before
isostasy plus the exported volume must be zero to round-off, or the run
fails. The result is the elevation change and the net sediment cover on the
grid. It is cached by planet, configuration and model version.

**Ground composition.** The terrain adds the change to the native terrain,
interpolated on the triangles the drainage routes on, so a valley that
follows a diagonal stays one trough. The native terrain departs from the
grid samples the evolution started from by up to hundreds of metres within
a cell. Adding the change alone would leave those departures standing under
an infill.
- **Thin cover drapes.** A cover thinner than 100 m drapes the native
  relief.
- **Thick cover fills.** A cover thicker than 300 m fills the sub-grid
  relief lows first, up to the level that holds its volume. Infills become
  the graded plains the evolution built, and higher hills stand out
  unchanged.
- Ground microrelief is buried on those plains.
- Grid samples keep their evolved elevation to a few metres.

**Effect.** Over 2 Myr, 6.4 × 10¹⁵ m³ is eroded. 3.1 × 10¹⁵ m³ is
deposited, 3.0 × 10¹⁵ m³ of it in lakes and closed bowls, and
3.4 × 10¹⁵ m³ reaches the sea. Mean land elevation falls by 26 m.

| Step | Lakes (Mkm²) | Overflowing / terminal | Ocean-drained (Mkm²) |
|---|---|---|---|
| 0 | 10.0 | 4,455 / 1,278 | 23.6 |
| 10 | 7.2 | 1,799 / 1,097 | 24.3 |
| 20 | 6.0 | 1,284 / 980 | 24.5 |
| 39 | 5.0 | 843 / 863 | 25.2 |

- **Lakes.** Lake area falls from 21 % to 13 % of land and lake volume
  halves. Most of the change is in overflowing lakes: their sills are cut
  down and they shrink or drain.
- **Closed basins survive.** Terminal lakes drop only from 1,278 to about
  950. Arid basins fill with sediment but stay closed.
- **Drainage.** The ocean-drained share rises from 50 % to 56 %. The
  largest river carries 59,000 m³/s. Large-discharge cells inside lakes fall
  from 90 % to 73 %.
- **Mountains.** Mountains are eroded, not flattened: median prominence is
  736 m and p95 elevation 4.1 km. Rebound keeps peaks while valleys deepen.

**Pitfalls fixed during the phase.**
- **Bowl-filling artifact.** A first version filled closed bowls to their
  spill and passed the excess to the neighbour beyond. Mutually spilling
  terminal pits then ping-ponged sediment onto two cells, raising them by
  more than 10 km. The fix was fill–spill–merge through the depression
  hierarchy.
- **Proportional burial.** Damping sub-grid relief by `e^(−D/λ)` left
  pitted infills. The current model fills lows first.
- **Same-window comparison.** The closure windows used to be chosen on the
  measured terrain. They are now chosen on the native terrain, so every
  variant is measured on the same windows.

**Limits.**
- **Ground closure.** Ground-level closure is 1.8 points above Phase 3
  (17.3 % against 15.5 % at 2.6 km). Erosion alone leaves it unchanged.
  The rise comes from thin draped sediment, whose elevation change varies
  from cell to cell over the native sub-grid relief.
- **Lake coverage.** Lake coverage is still high (13 %). It keeps falling
  with longer runs, but the duration was not tuned to a target.
- **Resolution.** The evolution resolves 10 km valleys only. Finer valleys
  remain those of Phase 3.

## Phase 5: water physics

**Changes.** All of them are in the global hydrology's water derivation
(`hydrology/global.rs`, `climate/water.rs`), versioned as global hydrology
v2. The climate model and the other hydrology modes keep the original
bucket bit for bit through its plain `step` and `periodic` functions.
1. **Sublimation.** The snow surface's share of evaporative demand, 30 % of
   PET over the snow-covered fraction, now draws on the snowpack itself.
   Before, it met only rain, melt and soil water, so glaciers and cold
   deserts had R/P = 1.
2. **Glacier flow.** Ice discharge used to become runoff in its accumulation
   cell. It now flows down the steepest descent of the terrain and melts
   where the degree-day capacity left after the local snowmelt allows, in
   the months of that capacity. Ice reaching the sea calves; ice reaching a
   pit melts there. Runoff is moved, never created.
3. **Lake evaporation.** Lake evaporation was `1.15 ×` the climate grid's
   land PET, not lapsed to the lake. It is now the Priestley–Taylor rate of
   a water surface (albedo 0.06) at the lake's own elevation and
   temperature. Frozen months sublimate at the snow share. The guard
   `E ≥ P − R` stays, so a lake never yields more water than the land it
   covers.
4. **Seasonal lake storage.** Overflowing lakes used to flatten their
   outflow completely. Each one is now a linear reservoir with time
   constant `A h / (1.5 Q)`, from an outlet weir `Q = 1.7 w h^1.5` with
   `w = 4.8 Q^0.5`. Ponds pass the seasons through, inland seas even them
   out, and annual means are unchanged.

The landscape evolution now includes the global hydrology version in its
cache key, because its water comes from the same code.

**Effect** on the evolved terrain, re-evolved with the new water:

| Flux (m³/s) | Value |
|---|---|
| Precipitation | 1,691,931 |
| Snowfall | 319,435 |
| Sublimation | 14,049 |
| Glacier discharge | 182,563 |
| — melting downslope of its accumulation cell | 117,364 |
| — calving | 8,552 |
| Runoff | 979,829 |
| Lake evaporation | 283,158 |
| To the ocean | 736,189 |
| Closure | −1.2 × 10⁻⁹ |

- **Glaciers.** About two thirds of the ice discharge now melts below the
  glacier, in the ablation season, instead of on the accumulation zone.
- **Sublimation.** Sublimation is energy-limited by the low PET of cold
  surfaces: 4 % of snowfall.
- **Lake evaporation.** Open water evaporates 1.2–1.4 times the old
  convention below 2 km (1,675 against 1,362 mm/yr at 0–1 km), and less
  between 3 and 4 km. Lakes lie lower and warmer than the climate grid's
  mean, and water is darker than land.
  - More closed basins now balance as terminal lakes: 1,155 against 954.
  - Endorheic land rises, and the ocean-drained share falls from 56 % to
    48 %.
  - On the Phase 3 terrain alone, the new water gives lakes on 16.9 % of
    land (against 21.2 %) and an ocean-drained share of 41 % (against
    50 %).
- **Evolution.** With less overflow and lower runoff, the 2 Myr evolution
  erodes less: 4.4 × 10¹⁵ against 6.4 × 10¹⁵ m³. Mountains therefore keep
  more relief: median prominence 797 m, p95 elevation 4.3 km. Lakes end at
  11.8 % of land.

**What is unchanged.**
- The runoff ratio stays at 0.58: sublimation is small, and the extra lake
  evaporation counts separately.
- Precipitation is the climate model's own, rebuilt on each terrain, so the
  corrected terrain already re-evaluates it.
- Glacier discharge is still 19 % of runoff. It follows from the remaining
  high terrain and the 2,000 mm glacier limit, not from a conversion error.

## Phase 6: river rendering

`GlobalRivers` (`hydrology/global/rivers.rs`) turns the routed drainage into
drawn rivers. The client builds it whenever `--hydrology global` is
selected, after the global hydrology is attached, so it follows the final
terrain: evolved, and regionally eroded if requested. The network takes
about 9 s to build for seed 42 and is not cached.

**Network.** The network is the routed drainage itself:
- Every cell with a mean discharge of at least 10 m³/s drains along its
  receiver.
- Every overflowing lake leaves through its spill edge, carrying the lake's
  outflow.
- Cells inundated by a lake are lake water, not river.

Edges join into reaches between headwaters, confluences, lake inflows,
lake outflows and mouths.

**Centrelines.**
- Each node snaps to the lowest ground within 5 km of its cell centre.
  Nodes are shared, so tributaries meet their trunk exactly.
- Between nodes, a least-cost path crosses a 10 km corridor on a 600 m
  grid. Ground above the edge's lower node costs one extra step per 50 m,
  so the river takes the valley floor and the lowest pass.
- Paths are smoothed along whole reaches, keeping confluences, lake shores
  and mouths fixed.
- Each river ends at the shore of the lake or sea it enters, or starts at
  the shore of the lake it leaves. The sea here is the fine coastline, not
  the coarse grid's: a river that reaches the sea between grid cells ends
  there as a mouth and does not continue offshore.

**Profiles.**
- Channel width is `4.8 Q^0.5` and depth `0.27 Q^0.39`.
- The bed is the least-squares non-increasing fit of the ground a channel
  depth below it, sampled at 650 m. It cuts rises and fills hollows in
  balance, and never stands above the bed arriving from upstream.
- The water surface lies one depth above the bed:
  - It is held at the stage where a river leaves or enters a lake, and at
    sea level at a mouth.
  - Backwater raises a river to the level of the water it enters.
  - No water surface or bed rises downstream (checked over the whole
    network).

**Terrain.** `Planet::with_global_rivers` grades the ground to the bed in
every terrain query:
- Across the channel, the ground is cut to the bed or filled up to it.
- Over a bank width, the ground blends back to its native height.
- Where a cut is deep, the walls are never steeper than the 0.6 threshold
  slope of the landscape evolution, so the cut leaves a gorge.
- The grading fades out between a quarter and one times the channel's
  influence radius (half-width plus bank or gorge wall). The banks widen
  by the footprint, so a tile mesh samples the channel smoothly or not at
  all.

**Drawing.** The ribbon builder of the legacy rivers was factored out and
now draws both networks. A tile that resolves a channel draws it at its
water surface, and leaves gaps where the ground stands above that surface.
A coarser tile lifts the ribbon above its filtered ground, as before.
Lakes are drawn as in Phase 5.

| Seed-42 river network (evolved terrain) | Value |
|---|---|
| Edges / reaches / vertices | 68,046 / 31,583 / 1,255,633 |
| Length | 748,700 km |
| Mouths / lake inflows / lake outflows | 2,863 / 6,419 / 1,399 |
| Bed cut below the 650 m ground, p50 / p90 / p99 / max | 18 / 488 / 1,140 / 3,328 m |
| Bed fill above the 650 m ground, p99 | 371 m |

**What the cuts show.** Most rivers lie in their valleys: the median cut
is 18 m. The long tail comes from places where 10.4 km routing crosses
ridges finer than its grid. Within its 10 km corridor, a centreline finds
no lower way around such a ridge, so the river cuts an antecedent gorge
through it. This is a limit of the routing resolution, which the phase was
not allowed to raise, not an error in the drawing. The gorges at least
keep a physical wall slope and a continuous water surface.

**Metrics.** The table's terrain and water metrics are unchanged by this
phase. The grading fades out at footprints of the channel's influence
radius, at most a few kilometres for the deepest gorges, so the 10.4 km
drainage grid does not see it. The closure test also runs without rivers.

**Tests.**
- Profiles never rise downstream.
- Valley rivers follow the valley floor.
- Channels carve only at footprints that resolve them.
- Outflows start and inflows end at the lake stage.
- Ridge crossings leave gorges no steeper than the wall slope.
- Rivers end at a fine coast that the drainage grid missed.
- The segment index covers the antimeridian.
