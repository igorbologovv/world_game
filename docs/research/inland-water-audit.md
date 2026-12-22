# Inland water audit: island-ch6 / k40-dt10000

Date: 2026-12-20. Branch: `experiment/mountain-coasts` (client `9bd3ead`, renderer at the pinned submodule commit).

This audit asks two questions about the evolved island window:

1. Does the simulation produce physically plausible rivers and lakes?
2. Does the rendered water represent the simulation results?

Nothing was changed. Landscape evolution was not rerun, the terrain was not modified, and no fixes were made. All measurements come from the saved run, its recovered snapshot (`hydrology-recovered.bin`), and a temporary read-only probe. The probe builds the planet the same way the client does: seed 42, revised terrain, `--landscape-window`, `--hydrology global`. It was removed from the renderer tree after use. It and the analysis scripts are kept in [`inland-water-audit/scripts`](inland-water-audit/scripts).

Every finding is labelled as one of:

- **Confirmed defect:** code and data show it.
- **Resolution limit:** a consequence of 260 m cells.
- **Hypothesis:** plausible but not verified.

## Summary

The water balance is exact. Global and per-lake closure is at machine precision, and the routing, accumulation and lake/spill topology are consistent. The problems lie in four places.

**1. Evolution.** Over 2 Myr, aggradation fills almost every lake bowl and channel trough up to its sill:

- Lake deposits total 336 km³, against 104 km³ of water still stored.
- Marine deposition builds a delta plain set exactly at sea level: 19 % of the final land, 4,444 km².
- Large rivers end up with a trough median of 0.02 m, so they have no bankfull channel left.

**2. Lake solver.** It is a static fill-to-sill balance on whole cells. Every cell lower than its sill counts as fully wet, at a stage equal to the sill, with no outlet head. On the filled flats this turns sub-metre irregularities into "lakes":

- 1,673 of 1,931 wet water bodies have a mean depth below 0.5 m.
- 37.5 % of the inundated area is shallower than 0.5 m.
- 831 "lakes" hold their water for less than a day.

These are wetlands, playas and channel through-flow, not lakes. This explains the "extensive shallow puddles".

**3. River hydraulics.** The water surface is the bed plus the Manning normal depth on the drainage-surface slope, with that slope clamped at 10⁻⁶. On flats this gives 7–13 m of water in 15–54 m wide channels (width/depth ≈ 4). The channel's capacity is never checked against the terrain, and nothing models overbank flow.

**4. Reconstruction and rendering.**

- Rendered ground is the native fine terrain plus the bilinear cell change, without burial.
- Rivers are drawn as straight D8 segments between cell centres, graded to the interpolated saved floor.
- Against that ground, the bed cuts up to 673 m and fills (embankments) up to 115 m (p99).
- At fine LOD, the river surface stands more than 0.5 m above the ground one channel width away at 53 % of vertices.
- At coarse LOD, ribbons are lifted a median 35 m (max 221 m) above the simulated water.

There is no continuous water-depth field. Water exists only as lake membership at a stage plus fixed-width ribbons.

The recommended direction:

- **Classify water bodies physically** from data already in the snapshot.
- **Compute river water surfaces** with downstream-controlled hydraulics on a maintained channel.
- **Derive a connected inundation depth field** from those surfaces and the actual terrain.
- **Make the window terrain reproduce the simulated cell means.**

All of this reuses `GlobalHydrology`, `GlobalRivers` and the shared hydraulics. No new hydrological system is needed.

## 1. Run and method

| | |
|---|---|
| Window | 920 × 840 cells at 259.97 m on the Mars-radius planet (R = 3,389.5 km), lattice 40,960 rows, origin (61,920, 24,280) |
| Evolution | `ChannelHillslope`, 2 Myr, 200 steps, channel initiation 0.1 km², initial terrain downsampled from k = 160 |
| Land | 23,167 km² final (18,716 km² initial; 4,444 km² new land from deposition) |
| Climate (final buckets) | P = 1,776 mm/yr, runoff = 787 mm/yr (R/P = 0.44), open-water E = 1,680 mm/yr; 30,350 land cells (arid side) have zero runoff |
| Snapshot | `hydrology-recovered.bin` (GLHYDRO1 v2), recovered by `landscape_lab export-hydrology` |

How each kind of measurement was made:

- **Hydrology statistics:** decoded directly from the snapshot and the run's raw `.f32/.u32/.u8` fields.
- **Rendered terrain and water:** sampled through `Planet::sample_terrain` at footprints of 0.65, 5.2, 20.7, 82.7, 331 and 1,324 m. These are the LOD 19, 16, 14, 12, 10 and 8 tile spacings, `2R/(2^L·20)`.
- **Inputs to the rendered terrain samples:** cell centres, 4 × 4 sub-cell points, and river cross-sections at 0, ±½w, ±w, ±2w, ±100 m and ±300 m, plus a 2 m lateral scan.

## 2. Pipeline as implemented

```text
landscape_lab (evolution, per step)                 client (--landscape-window, --hydrology global)
  Cells{mean, trough, fraction}                       WindowTerrain::load        delta = final − initial (bilinear)
  drainage = mean + f·t − t (f>0)                     WindowTerrain::load_hydrology  (snapshot, legacy receivers/Q)
  GlobalHydrology::route(drainage) ── lakes, Q ──►   GlobalRivers::build(for_window)   D8 straight segments, Q ≥ 10 m³/s
  channels: widen/incise/deposit, fill_depressions    Planet::compose_terrain:
  coastal_deposition (snap to sea level)                native(fp) + delta → lake_floor blend → GlobalRivers::sample (carve)
  ──► final.f32, trough, fraction, receiver, Q        world-terrain water.rs: ribbons (lift/widen) + global_lakes quads
```

The equations in force:

| Quantity | Equation | Source |
|---|---|---|
| Drainage floor | `z_d = h + f·t − t` if `f > 0`, else `h` | [`channels.rs:136`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/evolution/channels.rs#L136), [`evolution.rs:877`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/evolution.rs#L877) |
| Lake bowl net supply | `net(N) = supply + Σ_bands Σ_cells (P − E − R)·A`, with `E ≥ P − R` | [`balance.rs:1-24`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/balance.rs#L1) |
| Full-bowl volume | `V += A_c·(½(u−h) + (spill−u))`. Every band cell is whole-cell wet. | [`balance.rs:303`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/balance.rs#L303), [`:337`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/balance.rs#L337) |
| Overflow stage | `stage = spill` (no weir head) | [`balance.rs:341`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/balance.rs#L341) |
| Channel width | `w = 4.8 Q^0.5` (mean Q) | [`hydraulics.rs:50`](../../vendor/igor-renderer/src/planet_generation/hydrology/hydraulics.rs#L50) |
| Normal depth | `d = (Q n / (w √S))^0.6`, `S = max(ΔWS/L, 10⁻⁶)`, `n = min(0.03 + 0.35√(S−10⁻³), 0.07)` | [`hydraulics.rs:11-46`](../../vendor/igor-renderer/src/planet_generation/hydrology/hydraulics.rs#L11), [`global.rs:1062`](../../vendor/igor-renderer/src/planet_generation/hydrology/global.rs#L1062) |
| Lake seasonal damping | linear reservoir `τ = A h / (1.5 Q)`, weir `Q = 1.7 w h^1.5` | [`global.rs:1557`](../../vendor/igor-renderer/src/planet_generation/hydrology/global.rs#L1557) |
| River profile | `bed = min(monotone_fit(z_d along path), lake_head − d)`, `η = bed + d`, backwater `η ≥ η_downstream`; mouth `bed = −d` | [`rivers.rs:453-520`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/rivers.rs#L453) |
| Carve | flat bed over `w/2`, smoothstep banks over `max(2w, 25d, 150 m) + fp`, gorge wall slope 0.6, faded by footprint | [`rivers.rs:690`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/rivers.rs#L690), [`:886-893`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/rivers.rs#L886) |
| Coarse ribbon | `level = max(η, terrain_fp + 0.3 + 0.03·fp)`, half-width `≥ 0.2·fp`, unless `0.65w ≥ fp` | [`water.rs:160`](../../crates/world-terrain/src/orbital_geography/water.rs#L160), [`:255-289`](../../crates/world-terrain/src/orbital_geography/water.rs#L255) |

## 3. Lake formation and morphology

### 3.1 Basin identification and water level

Basins come from the depression join tree (`TerrainDepressions`) on the drainage floor `z_d`. The steady fill-spill-merge cascade ([`balance.rs`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/balance.rs)) fills each bowl band by band. It stops at one of two points:

- **Terminal (closed) lake:** where `net + ΔA·(P−E−R) < 0`. Exactly one cell is partially wet.
- **Overflowing lake:** at the sill. The surplus spills to the sibling bowl or the sea.

Both the stage and the volume are measured against `z_d`, the subgrid channel floor, not against the cell-mean surface. The same holds inside the evolution loop ([`evolution.rs:1165-1172`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/evolution.rs#L1165)).

### 3.2 Subgrid floors counted as whole-cell lake floors

**Confirmed defect, small in this run.** A cell is fully inundated once the stage passes its drainage floor, even when only its channel strip lies below the stage:

- 552 cells (35.4 km², 1.9 % of lake area) are wet only through their trough (`z_d < stage ≤ h`).
- Their median channel fraction is 2.7 %, so the true wetted area is about 1 km².
- The overestimate is therefore about 34 km².
- Across all lakes, the volume measured over the cell mean differs from the solver volume by less than 0.5 %.

The effect is small because aggradation has filled the troughs: their median depth is 0 on land and 0.02 m on large-river cells. It will grow in incising runs. The rendered floor follows the same convention: `lake_floor` blends the whole cell down to `z_d` ([`evolution.rs:934`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/evolution.rs#L934)).

### 3.3 Morphometry

| | Value |
|---|---|
| Water bodies | 2,441: 1,482 overflowing, 477 terminal, 482 dry sinks |
| Wet bodies | 1,931; 1,117 are a single cell and 1,541 are four cells or fewer |
| Area, volume | 1,813.8 km² (7.8 % of land), 104.1 km³, overall mean depth 57 m |
| Concentration | 185 lakes ≥ 1 km² hold 87 % of the area; 32 lakes ≥ 10 km² hold 65 % |
| Depth (stage − `z_d`), area-weighted p10/25/50/75/90/99 | 0.01 / 0.15 / 2.0 / 90.5 / 202 / 412 m |
| Inundated area shallower than 0.5 / 1 / 2 / 5 m | 37.5 / 44.5 / 50.0 / 56.9 % |
| Bodies with mean depth < 0.5 m / < 1 m | 1,673 / 1,749 (562 km², 31 % of lake area) |
| Mean/max depth ratio, lakes ≥ 1 km² (p25/50/75) | 0.21 / 0.30 / 0.43 |

![Lake depth classes](inland-water-audit/lake-depth-classes.png)

![Lake depth histogram](inland-water-audit/lake-depth-histogram.png)

The histogram's lowest bin includes depths clipped at 1 mm. Depth is bimodal: deep inherited basins of 100–400 m, and a broad sheet population from 1 mm to 2 m.

The largest lakes split into two groups:

| Lake | State | Area km² | Mean / max depth m | Outlet weir head m | Median infill Δh m | Floor std: initial → final m | Setting |
|---|---|---|---|---|---|---|---|
| 2400 | over | 164.5 | 144 / 261 | 0.49 | 5.7 | 62 → 67 | inherited deep basin |
| 2401 | over | 118.5 | 193 / 328 | 0.27 | 6.9 | 82 → 86 | inherited deep basin |
| 2426 | over | 72.2 | 97 / 455 | 1.04 | 34 | 157 → 128 | partly infilled |
| 2387 | over | 66.7 | 6.2 / 49 | 0.50 | 38 | 13 → 9 | infilled basin |
| 2327 | over | 34.7 | 0.4 / 1.0 | 1.24 | 36 | 6.7 → 0.3 | delta plain (100 % new land), Q = 128 m³/s |
| 2310 | over | 29.7 | 0.2 / 1.1 | 1.05 | 34 | 7.6 → 0.2 | delta plain |
| 2429 | over | 26.6 | 4.1 / 93 | 0.71 | 232 | 76 → 7.5 | upland basin filled by 232 m at 1,261 m elevation |
| 2432 | over | 21.5 | 5.0 / 90 | 0.67 | 469 | 171 → 11.5 | upland basin filled by 469 m |
| 2325 | over | 18.4 | 0.3 / 1.2 | 1.24 | 50 | 1.8 → 0.3 | delta plain |
| 1542 | term | 9.3 | 0.0 / 0.0 | – | 25 | 9.0 → 0.0 | dead-flat playa |

### 3.4 Why large lakes look like shallow puddles

**Confirmed: sediment deposition to the sill.**

- [`fill_depressions`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/evolution/channels.rs#L615) settles each bowl's terminal load with a hypsometric level solve: lowest ground first, a flat surface, never above the spill ([`channels.rs:695`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/evolution/channels.rs#L695)). [`Cells::deposit`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/evolution/channels.rs#L208) fills the trough first.
- Repeated over 200 steps, this levels basins to within centimetres to metres of their sills.
- Inundated cells were raised by a median 32 m (p90 131 m) of infill.
- Lake deposition totals 336 km³, against 104 km³ of water left. Lake share fell from 18.6 % to 7.9 %.
- Basin floors of 76–171 m relief end up with 7–12 m relief.

**Confirmed: deltas emerge at exactly sea level.**

- Coastal deposition fills accommodation to a level of 0 m and snaps exhausted cells to 0 ([`deposition.rs:281`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/evolution/channels/deposition.rs#L281)). There is no topset gradient, levees or distributaries.
- 8.6 % of land lies below 1 m and 14.7 % below 3 m.
- 1,229 wet bodies (525 km², 29 % of lake area) lie on formerly marine land, with a median mean depth of **0.01 m**.

**Confirmed: the water-level calculation.**

- An overflowing stage equals the sill exactly, and every band cell is fully wet. On a filled flat, the "lake" is every cell a few centimetres below the sill.
- For 982 of 1,454 overflowing lakes (384 km²), the mean depth is below the outlet weir head that their own outflow would need, `h = (Q/(1.7·4.8√Q))^(2/3)`.
- The median residence time `V/Q` is 0.49 days. 831 bodies (264 km²) exchange their water within a day.
- Hydraulically, these are reaches of the through-flowing river, not ponded lakes.

**Resolution limit.** A 260 m cell cannot hold the 15–54 m channel that would drain such a flat. The evolution can represent one only as a trough, and deposition removes it (see §5).

**Basin geometry.** The deep lakes (2400, 2401, 2402, 2413, 2419, 2424: 110–309 m mean depth) are basins from the initial terrain with small catchments, 2–3 × the lake area. Little sediment reaches them.

**Hypothesis:** a 2 Myr Earth-like landscape would have breached some of these sills. This needs a comparison against outlet incision on flooded troughs ([`channels.rs` test `flooded_and_abandoned_floors_keep_their_trough_and_the_outlet_still_incises`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/evolution/channels.rs#L1350)), and was not verified.

**Hypothesis:** the D8-aligned 2–10 m stripes inside deep lakes, visible in the depth map, are inlet-to-floor deposits from `lake_settle` along receiver links. Not verified.

## 4. Lake water balance

| Check | Result |
|---|---|
| Global closure: runoff − replaced + lake P − lake E − ocean − terminal | 2.3·10⁻¹¹ m³/s (ocean 539.05 m³/s) |
| Bucket P − ET − R | 3.5·10⁻⁸ m³/s, which is the glacier transfer; bucket residual 1.5·10⁻¹² |
| Overflowing: outflow − (inflow + P − E) | 0 (max) |
| Terminal: inflow + P − E | 2.2·10⁻¹⁶ (max) |
| `E ≥ P − R` on every cell | holds (0 violations) |
| Overflowing lakes, E / (inflow + P) | p50 0.09, p90 0.55 |
| Terminal lakes | 477, 61.4 km², freeboard (spill − stage) p50 0.02 m; lake E/P p50 3.7 |
| Dry sinks | 482 with zero supply: floors in zero-runoff cells, catchments p50 0.9 km² |

The ledger is exact, and closed and overflowing lakes are consistent with their balances and natural sills. Spill edges are verified terrain crossings, as `GlobalHydrology::validate` requires. Processes the model omits:

- **No infiltration losses from lakes or channels, and no lateral groundwater.** Recharge returns as baseflow in the same cell. These are model scope limits, not bugs.
- **Terminal lakes have a constant monthly state,** and only overflowing lakes damp their regime. The seasonal stage swing is therefore not represented.
- **Water bodies cannot be classified from what is stored.** The snapshot does allow an estimate:
  - For overflowing lakes, the weir-head swing between the lowest and highest month is p50 0.22 m (p90 0.95 m). 1,078 lakes (484 km²) are shallower on average than that swing.
  - For terminal lakes, inflow seasonality alone gives a stage swing of p50 0.96 m, against a median mean depth of about 0 m. Most of them are seasonal playas.
  - Distinguishing permanent lakes, seasonal ponds and playas, wetlands and channel through-flow therefore needs no new simulation, only a classification (§9, P1).
  - Monthly lake evaporation is not stored. It would be needed for a terminal-lake drawdown estimate beyond inflow seasonality.

## 5. River hydraulics

### 5.1 Network extent and the 10 m³/s threshold

| Selection | Channel length | Density |
|---|---|---|
| Evolution channels (A ≥ 0.1 km²) | 65,612 km | 2.83 km/km² |
| Q ≥ 0.1 m³/s | 5,499 km | 0.24 km/km² |
| Q ≥ 1 m³/s (catchment ≈ 27 km²) | 1,732 km | 0.075 km/km² |
| **Q ≥ 10 m³/s, drawn** (catchment ≈ 162 km²) | 594 km (637 km of centrelines, 293 reaches, 8 mouths) | 0.026 km/km² |

**Confirmed limitation.** `GlobalRiverConfig::default().min_discharge_m3_s = 10` ([`rivers.rs:76`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/rivers.rs#L76)) was tuned for the 10 km planetary grid and carried over unchanged to the 260 m window. The drawn network is 0.9 % of the evolution's channels.

Streams of 1–10 m³/s are 5–15 m wide. They are physically meaningful and visible in aerial and ground views. The threshold should be a rendering-visibility rule. A physical criterion (Q, S, τ_c) belongs to the network ([architecture §13](planetary-hydrology-architecture.md#13-channel-initiation-and-hydraulic-geometry)).

### 5.2 Discharge, width, depth, velocity, slope and roughness (drawn cells, mean flow)

| | p10 | p50 | p90 | max |
|---|---|---|---|---|
| Q m³/s | 13.4 | 32.1 | 109 | 127.5 |
| w m (`4.8√Q`) | 17.6 | 27.2 | 50.1 | 54.2 |
| d m | 0.52 | 0.87 | 7.2 | 12.8 |
| v m/s | 0.18 | 1.45 | 1.79 | 3.57 |
| S | 0 (clamped) | 0.014 | 0.029 | 0.23 |
| Froude | 0.016 | 0.53 | 0.70 | 1.78 (3.8 % > 1) |
| w/d | 4.2 | 33 | 41 | – |

The saved `flow_depth.f32` matches the recomputation (median ratio 1.000, p1/p99 0.998/1.001). The hydraulics code is applied as written. The problems lie in its inputs and assumptions.

**Confirmed defect: clamped-slope depths.**

- 10.6 % of drawn cells have a zero drainage-surface slope (filled flats, lake approaches), so `S = 10⁻⁶`.
- Normal depth there reaches 7–13 m, at w/d ≈ 4.2 and v ≈ 0.15 m/s.
- This breaks the wide-channel assumption `R ≈ h` stated in [`hydraulics.rs`](../../vendor/igor-renderer/src/planet_generation/hydrology/hydraulics.rs#L1).
- Physically, a flat reach is controlled from downstream by the lake, sea or junction stage, and its energy slope is set by the flow. It is not a 10⁻⁶ normal-flow reach.

**Confirmed defect: capacity inconsistent with discharge.**

- For 61 % of drawn-river cells, the mean-flow water surface `z_d + d` lies above the cell-mean elevation: p50 +0.61 m, p90 +7.2 m.
- At peak month (Q_peak/Q_mean ≈ 2.3, stage +0.48 m p50 and +1.14 m p90), the share is 63 %.
- Natural alluvial channels carry the mean flow well inside their banks. Bankfull is a flood of roughly 1–2 years' recurrence.
- The evolution keeps a trough only until deposition fills it, and that is now the common case (median 0.02 m). So the channel geometry stores almost no capacity.

**Confirmed: no overbank or floodplain flow anywhere.** The ribbon half-width is fixed at `0.5w` (drawn `1.1·0.5w` when resolved). Nothing spreads water beyond the channel when the stage exceeds the banks.

### 5.3 Continuity

- **Discharge** is exactly accumulated, and `validate` bounds the error at 10⁻⁹.
- **Confluence water levels** are tied by the backwater pass.
- **Lake inflows end at the stage, outflows start at it, and mouths end at 0 m.** This is asserted in `evolved_window_water_streaming`.

**Confirmed side effect.** To reconcile normal depth with fixed heads, the bed is lowered below the saved floor ([`rivers.rs:453,460,520`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/rivers.rs#L453)) by p90 8.4 m, p99 12.1 m and up to 24.2 m. That is extra incision that the evolution never produced.

An outlet also leaves its lake at `stage − d`. That carves a channel deeper than the sill which, if it existed, would control the lake below its computed stage. The sill elevation and the outlet hydraulics are not solved together.

## 6. Terrain and channel reconstruction

**What the window terrain is.** `native(p, fp) + bilinear(final − initial)` ([`planet_generation.rs:911`](../../vendor/igor-renderer/src/planet_generation.rs#L911), [`evolution.rs:965`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/evolution.rs#L965)). Unlike `LandscapeEvolution::evolved_height_m`, it has no burial of native relief under thick cover. The lake floor is then blended to `z_d` ([`:924`](../../vendor/igor-renderer/src/planet_generation.rs#L924)), and the rivers carve last ([`:953`](../../vendor/igor-renderer/src/planet_generation.rs#L953)).

| Discrepancy (fine LOD unless noted) | Value |
|---|---|
| Window terrain at cell centre − evolution cell mean | p1/p99 −69/+88 m; \|Δ\| > 10 m on 23 % of land cells |
| 4 × 4 sub-cell mean − cell mean | area-weighted +0.47 m; p1/p99 −67/+82 m |
| Same at coarse footprints | 331 m: p50 +4.1, p90 +59 m; 1,324 m: p50 +25.5, p90 +193 m |
| Sub-cell relief (std) on cells infilled by > 50 m | p50 4.1, p90 18.3 m. Native relief survives under hundreds of metres of fill: pitted, dry micro-basins. |
| Lake-floor reconstruction (with − without hydrology), lake cells | p1 −24, p50 +1.7, p99 +100 m |
| River carve (with − without), drawn cells | p1 −408, p50 −6.7, p99 +101 m |

Findings:

- **Confirmed: the window terrain reproduces the simulated cell means only on average.** Locally it carries the initial terrain's sub-cell relief and the initial-downsampling offsets, ±70–90 m. The lake reconstruction and river carve then override it, by up to +100 m and −408 m.
- **Confirmed: excessive incision and artificial embankments.**
  - The bed graded to the interpolated saved floor lies below the uncarved window ground by p50 11 m, p90 135 m, p99 427 m, max 673 m.
  - It lies above the ground at 24.6 % of vertices, with a p99 fill of 115 m.
  - The cause is a straight 260 m chord between two saved floors that crosses whatever native sub-cell relief lies between them.
  - Inside `w/2` the saved floor is authoritative ([`rivers.rs:690`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/rivers.rs#L690)), so fills become causeways.
  - The 0.6 gorge-wall limit turns deep cuts into wide trenches.
- **Confirmed: angular river paths.**
  - Window rivers use `corridor_m = 0` ([`rivers.rs:70`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/rivers.rs#L70)), straight segments between cell centres ([`:330`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/rivers.rs#L330)), and no smoothing ([`:566`](../../vendor/igor-renderer/src/planet_generation/hydrology/global/rivers.rs#L566)).
  - Turning angles at drawn D8 nodes: 0° 46.4 %, 45° 43.8 %, 90° 9.7 %. 44.6 % of edges are diagonal.
- **Original data against the recovered snapshot:**
  - 5 receiver differences.
  - Maximum |ΔQ| of 9.32 m³/s; only 2 cells with Q ≥ 1 differ by more than 1 %.
  - `area.f32` agrees, with 2 of 93,729 cells off by more than 1 %.
  - `lake.u8` marks 28,562 inundated cells against 28,636 recovered, a 99.98 % agreement on land.
  - Rendered rivers use the original receivers and discharges, as intended. The recovery is not a significant error source.

**Resolved by the simulation and needing subgrid reconstruction:**

| Resolved (≥ 2–3 cells, ≥ 0.5–1 km) | Not resolved (needs reconstruction) |
|---|---|
| Drainage topology, catchments, discharge and monthly regime | Channel cross-section, banks, bankfull depth (all channels ≤ 54 m = 0.21 cell) |
| Lakes ≥ ~0.3 km² (≥ 4–5 cells): stage, volume, sill | Single-cell lakes (1,117), ponds, shoreline position within a cell |
| Valley-scale relief and basin infill volumes | Floodplain width, levees, meanders, distributaries, channel planform (D8) |
| Sediment budget, delta volume | Delta topset gradient, micro-relief of filled plains |

## 7. Actual inundation

**Confirmed: no spatially continuous water-depth field exists.** Water consists of:

- lake membership per cell, plus a stage;
- 1D river profiles `(bed, η, Q)`, drawn as fixed-width ribbons;
- `GlobalHydrology::water_depth_m(cell)`, which returns one standing or normal depth per cell.

The river boundary is not the intersection of `η` with the terrain. Measured on the rendered fine terrain:

- The ground stays below the river surface for a median 3.25 w laterally (96 m), p90 86 w (2.0 km).
- In 65 % of cases it extends beyond 2w, and in 17.7 % beyond the 1.5 km scan limit on at least one side.
- A real water surface at `η` would flood these areas, if they are hydraulically connected. The renderer shows a strip of width `w` standing above them.

![River perching](inland-water-audit/river-perching.png)

**Reconstructing connected inundation without flooding unrelated depressions.** The [architecture document §16](planetary-hydrology-architecture.md#16-inundation-seasonality-and-deltas) already defines the connection stage

`H_connect(x) = min over paths π from reach C to x of max_{y∈π} z(y)`.

A location is wet from reach `C` if `η_C(s(x)) > H_connect(x)`, with depth `η_C(s(x)) − z(x)`. Here `s(x)` is the station on the reach that the flow path from `x` reaches (nearest-drainage assignment).

Both quantities come from one priority-flood (Dijkstra on max-elevation) from the reach and lake controls over a local fine DEM. This cost is O(n log n) per tile. Unrelated depressions behind a sill higher than `η` stay dry by construction.

**The existing regional surface-water solver** ([`surface_water.rs`](../../vendor/igor-renderer/src/planet_generation/surface_water.rs)) is conservative and positivity-preserving, with a donor-limited storage-cell integrator. Those are useful properties. It cannot be reused as is:

- Its site is hard-coded: seed-42 coordinates, 2,000² cells at 10 m.
- Its flux is a dimensionless relaxation, `0.16·Δhead` per step, with no friction law, so velocities and transient depths have no physical time scale.
- It is driven by uniform storm rain with open boundaries. `GlobalHydrology::region_boundary` is computed for it but only printed ([`ocean_planet.rs:537`](../../apps/world-client/src/ocean_planet.rs#L537)).

Its integrator (`FlowGrid`) could host a local-inertial flux law, `q = (q − g h Δt ∂η/∂x)/(1 + g n² |q| Δt / h^{7/3})` (Bates et al. 2010). Boundary inflows would come from `region_boundary`, and the resulting validation solver would check the steady reconstruction on sample tiles.

| Approach | Physics | Cost | Role |
|---|---|---|---|
| Steady 1D profile + connectivity (`H_connect`) inundation | Gradually varied flow along reaches; static lateral surface | Low: O(n log n) per tile, cacheable | **Runtime and authoritative** |
| Cross-sectional reconstruction (stage-dependent `A_c(η)`, `w(η)` from the terrain section) | Manning conveyance on the real section; overbank when `η > bank` | Low per station | Provides `η(Q)` ratings for the 1D solver |
| Local 2D shallow water (local-inertial on `FlowGrid`) | Lateral flow, flood dynamics, wetlands | High: hours per 20 km tile at 10 m | **Offline validation and calibration only** |

## 8. Rendering and LOD

| Footprint (LOD) | 0.65 m (19) | 5.2 m (16) | 20.7 m (14) | 82.7 m (12) | 331 m (10) |
|---|---|---|---|---|---|
| River centre dry (ground > η + 0.25) | 0 % | 0 % | 0 % | 42 % | 75 % |
| `river_water` present in sample | 100 % | 100 % | 26 % | 0 % | 0 % |
| Ribbons treated as resolved (`0.65w ≥ fp`) | 100 % | 100 % | 40 % | 0 % | 0 % |
| Drawn ribbon above simulated η, p50 / p90 / max | 0 | 0 | 0.28 / 0.43 / 0.64 m | 2.2 / 13 / 29 m | 35 / 143 / 221 m |
| Drawn half-width / true half-width (p50) | 1.1 | 1.1 | 1.15 | 1.27 | 5.1 |
| Rendered lake area (solver 1,813.8 km²) | 1,720 km² (−5.2 %) | – | – | 1,722 km² | 1,606 km² (−11.5 %) |
| Solver-wet area rendered dry | 9.6 % | – | – | 9.6 % | 15.3 % |

- **Confirmed: ribbons are artificially raised at coarse LOD.**
  - The carve fades for `fp ≳ 0.25 × influence`, while the native terrain filtered at that footprint sits above the evolution's cell means: +25 m median at 1.3 km.
  - Unresolved ribbons are lifted over that terrain by `0.3 + 0.03·fp` ([`water.rs:160`](../../crates/world-terrain/src/orbital_geography/water.rs#L160)), so the drawn level departs from `η` by tens to hundreds of metres.
  - The ribbons are widened to at least `0.2·fp` ([`water.rs:258`](../../crates/world-terrain/src/orbital_geography/water.rs#L258)).
  - These choices are deliberate visibility aids, but they make the apparent width and elevation LOD-dependent.
- **Confirmed: the shoreline moves with LOD.**
  - Lake quads are emitted where a corner lies in the lake's support and some corner's tile height is below the stage ([`water.rs:342-380`](../../crates/world-terrain/src/orbital_geography/water.rs#L342)). The terrain depth test draws the shore.
  - Rendered area falls from −5 % at fine LOD to −11.5 % at 331 m, as the coarse terrain rises over shore cells.
  - The interpolation support of `WindowTerrain::lake_surface_at` also wets 60 km² outside solver-wet cells. The quad rule can extend sheets by up to one more quad.
- **Confirmed: fine LOD has no dry gaps,** because the integration test asserts them away. The test checks only "ground above water". It never checks "water above adjacent ground", so the perched surface of §7 passes.

**Proposed diagnostic visualization.** This is independent of decorative shaders.

**The query.** A debug mode in `world-terrain` colours terrain fragments by `depth = η(x) − z_rendered(x, fp)`, where `η(x)` comes from a single planet query: `Planet::water_state(point) -> {η, kind, source_id, solver_wet}`. Depth bins are < 0.1, 0.1–0.5, 0.5–2, 2–10 and ≥ 10 m, on a sequential single-hue ramp.

**Overlays:**

- solver-wet but rendered-dry, and rendered-wet but solver-dry, as two contrasting outlines;
- ribbon level − `η` (lift), as a diverging colour on the ribbons;
- `η − ground` at ±w (perching), shown as in the figure above;
- drainage-cell boundaries and D8 edges at the window scale.

**Rules for the mode:**

- Show no lift and no widening, so the mode exposes LOD effects instead of hiding them.
- Pair it with the existing probe as a headless regression test that reports the tables in this section for several LODs.

## 9. Proposed solutions, by priority

| P | Change | Owner area | Needs evolution rerun? | Expected effect |
|---|---|---|---|---|
| **P0** | Diagnostic depth/inundation view and headless audit test (§8) | `world-terrain` water, renderer query | No | Makes every later step measurable |
| **P1** | **Water-body classification** from the snapshot: depth, outlet head, residence time, seasonal swing. Examples: *lake* if mean depth ≥ max(2 m, 2 × seasonal swing, weir head) and τ ≥ 30 d; *channel through-flow* if mean depth < weir head or τ < 1 d; *seasonal pond/playa* if terminal and depth < swing; *wetland/marsh* otherwise when < 2 m. Render only lakes as sheets; give the others their own surface treatment or none. | `hydrology::global` (new derived table), `water.rs` | No | Bodies of ≥ 1 m mean depth cover 1,252 km² (182 bodies, 5.4 % of land), against 1,814 km² now; removes the puddle mosaic |
| **P2** | **River water surface by gradually varied flow** from downstream controls (sea 0 m, lake stage + weir head, trunk η), on a channel bed with bankfull geometry `Q_bf ≈ peak-month Q` and `w/d` within [10, 100]. Replace the 10⁻⁶ normal-depth fallback. Include the outlet weir head in the overflowing stage. | `hydraulics.rs`, `rivers.rs` | No (rendering-side profile) | Removes 7–13 m flat-reach depths and most bed lowering below the saved floor |
| **P3** | **Inundation depth field** from `η` and the rendered fine terrain via `H_connect` priority-flood per tile, cached by `(reach, tile)`. Water extent becomes the terrain intersection; ribbons become a fallback below the footprint. | renderer `hydrology::global` + `world-terrain` | No | Removes perched strips (53 % of vertices); floodplain inundation appears where connected |
| **P4** | **Reconstruction consistency.** Make window terrain mean-preserving per cell: subtract the native sub-cell mean and apply burial like `LandscapeEvolution::evolved_height_m`. Route window centrelines through the lowest sub-cell ground (corridor ≤ ½ cell, then smoothing). Cap fills inside the channel at the levee height. Report every bed change. | `evolution.rs` `WindowTerrain`, `rivers.rs` | No | Cuts the 427–673 m cuts and 115 m fills; removes pitted plains |
| **P5** | **Evolution physics** (next run): keep a bankfull trough under aggradation (overbank deposition builds floodplain and levees); give deltas a topset gradient (10⁻⁵–10⁻⁴) instead of snapping to sea level; prograde lake infill from inlets; include outlet head in lake stage during evolution. | `evolution/channels*` | **Yes** | Removes the cause of filled flat basins and the sea-level delta plain |
| **P6** | **LOD.** Never draw water above `η`. Below the resolved footprint, carve a footprint-consistent minimum-filtered channel into coarse terrain, or draw a coverage fraction. Clip lake quads to the solver support at coarse LOD. | `water.rs`, `rivers.rs` carve | No | Stable shoreline and level across LODs |
| P7 | Separate the physical channel network (Q/S/τ_c) from the visibility threshold; draw Q ≥ 1 m³/s (1,732 km) at aerial/ground LOD. | `rivers.rs` config, `water.rs` | No | Drainage density closer to the evolved network |

Do not deepen lakes or lower sills to hide P1 and P5 issues. The shallow sheets are a correct consequence of the stored terrain under the current definitions.

## 10. Validation criteria

**Numerical (automated, per build):**

- **Mass:** global closure ≤ 10⁻⁹ × runoff; per-lake residual ≤ 10⁻⁷ × throughput (already enforced); 2D validator volume residual ≤ 10⁻⁸.
- **Profiles:** η is non-increasing downstream; confluence level mismatch is 0; `η = stage + h_weir` at outlets and 0 at mouths; bed lowering below the saved floor is reported and ≤ 1 m outside explicit controls.
- **Water against terrain:** at the resolved footprint, |η − ground| at the wetted edge ≤ 0.25 m. No connected ground below η within 2w stays unwetted (the perching metric of §7 → 0).
- **Coverage:** rendered wet area within 2 % of the authoritative inundation at fine LOD and within 5 % at the regional LOD; shoreline offset ≤ 1 footprint.
- **LOD invariance:** the drawn water level never exceeds η by more than `max(0.25 m, 0.01·fp)`.
- **Window terrain:** area-weighted sub-cell mean − cell mean |·| ≤ 0.5 m, p99 ≤ 5 m; sub-cell relief on cells with cover > 2 × burial relief ≤ 1 m.

**Physical (diagnostic ranges, Earth-calibrated, to be checked for Mars gravity and climate):**

- Hydraulic geometry: `w ∝ Q^b` with b 0.4–0.6, `d ∝ Q^f` with f 0.3–0.45, `v ∝ Q^m` with m 0.1–0.2; alluvial w/d 10–100; mean-flow Froude < 1 outside steep reaches; v 0.3–3 m/s.
- Channel capacity: the mean flow stays in-bank; bankfull is exceeded in roughly 1 year in 1.5–2.
- Lakes: mean/max depth 0.3–0.6 for permanent lakes (currently 0.30 median for lakes ≥ 1 km²); permanent residence time ≥ 30 days; humid-region lake cover a few percent of land.
- Deltas: topset gradients 10⁻⁵–10⁻⁴, distributary splits that conserve Q.
- Seasonal water bodies: depth ≤ seasonal swing implies part-year exposure; the reported permanence agrees with the monthly storage cycle.

## 11. Recommended architecture

All of this builds on the existing layers ([architecture §17](planetary-hydrology-architecture.md#17-immutable-data-and-runtime-queries)). No parallel hydrology is introduced.

```text
GlobalHydrology (existing)     topology, depressions, lakes, Q + monthly regime, sills     ── authoritative, LOD-free
  + WaterBodyClass (P1)        lake | through-flow | seasonal pond/playa | wetland         ── derived, cached in snapshot
GlobalRivers (existing)        reach graph, centrelines (P4), controls
  + ReachHydraulics (P2)       bed z_b(s), section ratings A_c(η), w(η); η(s, month)        ── hydraulics.rs shared solver
InundationTiles (P3, new layer, not a new hydrology)
                               per terrain tile: H_connect, source reach id, depth(month)   ── derived from η + rendered terrain, cached
Planet::water_state(point,fp)  single query for rendering, gameplay and the debug view
surface_water::FlowGrid        local-inertial validator on sample tiles                    ── offline only
```

**Planetary scalability.** These figures are for a Mars-radius planet, 144 M km².

**Precompute globally at 2–10 km, as now:** drainage, depressions, lake stages, volumes and classes, catchment Q and monthly regime, and sill and mouth controls. The 10 km planetary grid holds 1.44 M cells, about 44 MiB at 32 B per cell.

**Precompute sparsely along reaches:** centrelines, bed profiles, section ratings and `η(s, month)` for Q ≥ 1 m³/s. Scaled by this island's density of 0.075 km/km² at Q ≥ 1, that is about 0.08 × land area in kilometres of reach. 1 M km² of land gives 75,000 km, or 250,000 vertices at 300 m, about 10–20 MB with 12 monthly levels. Continents scale linearly. The 0.24 km/km² Q ≥ 0.1 network is about 3 × that.

**Reconstruct on demand and cache per terrain tile:** inundation depth, `H_connect`, shoreline, banks, and streams below the stored threshold. Small streams use local flow accumulation on the tile DEM, seeded by the parent reach's boundary discharge (`region_boundary`, which already exists).

**Do not store uniform fine grids.** At 210 m the planet needs 3.27·10⁹ cells, about 98 GiB, as [architecture §18](planetary-hydrology-architecture.md#18-planetary-memory-and-spatial-indexing) already shows.

**Landscape evolution at window resolution** stays an offline, regional product. Its outputs must be mean-preserving (P4) so they compose with the planetary layers.

**Avoid redundancy:**

- Keep one discharge source (`GlobalHydrology`), one profile representation (`GlobalRivers`), and one hydraulics module (`hydraulics.rs`).
- The legacy `rivers/`, watershed-pilot and regional-water paths should not be extended for this work.
- The regional solver becomes the validator, not a runtime system.

## 12. Limitations of this audit

- All results come from one run and one seed. Earth-calibrated physical ranges are applied to a Mars-radius world with its own climate model.
- The seasonal stage swings in §4 are estimates: weir head for overflowing lakes, inflow seasonality only for terminal lakes.
- The 2D comparison in §7 was not run. Its role and cost are estimated, not measured.
- Rendered quantities were sampled through the terrain query at tile footprints, not captured from GPU frames. Tile-bilinear heights between vertices were not reproduced exactly.
- The hypotheses in §3.4 (sill breaching, D8 deposit stripes) and the source of the coarse-footprint terrain bias (+25 m at 1.3 km) were not traced.

## Reproduction

```sh
# Read-only probe. It was a temporary renderer example during the audit; copy it back to run it.
cp docs/research/inland-water-audit/scripts/zz_inland_water_audit.rs vendor/igor-renderer/examples/
cd vendor/igor-renderer && cargo run --release --offline --example zz_inland_water_audit -- \
    island-ch6/k40-dt10000 /tmp/probe all && rm examples/zz_inland_water_audit.rs && cd ../..
# Analyses (numpy, matplotlib)
cd docs/research/inland-water-audit/scripts
python3 lakes.py; python3 lakes2.py; python3 rivers.py; python3 angles.py; python3 balance.py; python3 resid.py
AUDIT_PROBE=/tmp/probe python3 rivprobe.py; AUDIT_PROBE=/tmp/probe python3 cellprobe.py; AUDIT_PROBE=/tmp/probe python3 figs.py
```

The probe needs about 10 s for rivers and 30 s for the cell and sub-cell sampling on this machine.
