# Landscape evolution: regional resolution experiment

Seed 42, `--terrain-deformation revised`, branch `experiment/mountain-coasts`
(renderer `db17bf2`, client `1801015`). Regional experiment only: the
planetary generation is unchanged (global hydrology and evolution hashes are
bit-identical to the previous code at 128 and 1024 rows).

## Question

Does the planetary landscape evolution (2 Myr, stream power, sediment,
hillslopes, isostasy) give the same landscape when it runs on a finer grid?
If it does not converge, the 10.4 km result cannot be the authoritative
surface, whatever the post-processing.

## Method

- **Same model at every resolution.** A drainage grid can be a window of a
  finer global latitude–longitude lattice with `1024·k` rows
  (`DrainageGrid::window`). `LandscapeEvolution::simulate_window` runs the
  unchanged terrain sampling, geology, climate buckets, routing, incision,
  sediment, hillslope and isostasy code on that window. Windows at
  different k cover the same ground: every 10.4 km cell is exactly k × k
  fine cells.
- **Same inputs.** Native revised terrain, sampled at each grid's own
  spacing (the terrain function's bands finer than the spacing are faded,
  as on the planetary grid). Same geology, climate, parameters
  (`EvolutionConfig::default` except steps), 2 Myr, climate refresh every
  250 kyr.
- **No artificial boundary.** The region is an island bordered by sea on
  every side (about 19,000 km², up to 3.3 km high, 18.5° S, 94.1° E; the
  nearest other land is 166 km away). Every drainage path ends at the sea
  inside the window. Window `--x0 1548 --y0 607 --cols 23 --rows 21` in
  10.4 km cells.
- **No carving.** Rivers and lakes are read from the routed drainage of the
  evolved terrain itself.

## Checks

- **Window = planetary computation.** At k = 1 the window reproduces the
  planetary evolution on the same cells to 0.1 mm without isostasy (78 of
  185 land cells bit-identical, the rest f32 rounding). With isostasy the
  difference is 8 m mean, 15 m max, of up to 1.2 km of change. That is
  land outside the window: the flexural smoothing reaches about twice the
  120 km radius. Routing, incision and sediment are exactly local to a
  closed domain; isostasy is not, so tiles need a halo of about 250 km or a
  coarse global solve for it.
- **Mass.** Every step closes the sediment budget to 10⁻¹⁴ relative at
  every resolution.
- **Time step.** dt = 10 kyr is converged at 1 km (50, 10, 2.5 kyr agree
  within 1–2 % on every metric except the small lake numbers) and at 260 m
  (10 and 2.5 kyr agree; 50 kyr leaves more lakes). 130 m and 65 m were
  run at 10 kyr only.

## Results

Full tables: `metrics.md` and `common.md` in the run directory. Key rows
(final state after 2 Myr, dt = 10 kyr):

| | 10.4 km | 1.04 km | 520 m | 260 m | 130 m | 65 m |
|---|---|---|---|---|---|---|
| eroded, km³ | 5132 | 1915 | 1296 | 839 | 524 | 336 |
| mean land change, m | −231 | −74 | −46 | −27 | −15 | −8.5 |
| slope p50 / p90 at a common 2.08 km scale | – | 0.069 / 0.192 | 0.069 / 0.192 | 0.070 / 0.193 | 0.071 / 0.194 | 0.072 / 0.197 |
| valley depth p50 (A ≥ 10 km², highest ground within 2.5 km), m | – | 235 | 260 | 273 | 266 | 247 |
| drainage density A ≥ 100 km², km/km² | – | 0.058 | 0.061 | 0.060 | 0.057 | 0.049 |
| sea outlets A ≥ 100 km² | 44 | 21 | 20 | 19 | 20 | 20 |
| lake share of land | 0 | 1.4 % | 1.9 % | 3.8 % | 6.1 % | 8.9 % |
| endorheic share of land | 0 | 0.9 % | 2.0 % | 3.6 % | 4.1 % | 4.3 % |
| initial lake share (before evolution) | 1.6 % | 14.1 % | 16.4 % | 18.0 % | 19.6 % | 21.0 % |

Against the 65 m run on common 1.04 km cells:

| | 1.04 km | 520 m | 260 m | 130 m |
|---|---|---|---|---|
| RMS elevation difference, m | 161 | 103 | 60 | 27 |
| RMS erosion difference, m | 141 | 91 | 54 | 26 |
| IoU of the 10 largest basins | 0.67 | 0.85 | 0.90 | 0.94 |

### What converges

- Slope distribution at a common scale, the number of outlets and the
  basin geometry. The basin IoU rises and the RMS differences shrink by
  about half per halving of the spacing, so the large-scale drainage
  pattern approaches a limit.
- Valley depth and the density of the larger network looked converged
  between 520 m and 130 m but fall again at 65 m (266 → 247 m and
  0.057 → 0.049 km/km²), as more of the trunk network turns into lakes.

### What does not converge

- **Eroded and exported volume** fall by about a third per halving of the
  spacing (1915 → 1296 → 839 → 524 → 336 km³), and mean lowering with
  them, down to 65 m.
- **Lakes and endorheic area grow** with resolution (1.4 → 6.1 → 8.9 % and
  0.9 → 4.1 → 4.3 %).

Measured mechanism:

- The native terrain at finer spacing holds more closed depressions before
  any evolution: 14 % of land is lake at 1 km, 20 % at 130 m. At 260 m and
  finer, 98–99 % of initial cells with Q ≥ 100 m³/s are inundated. This is
  the closure that the diagnosis (§6) found for the crest-type sub-grid
  bands.
- Inundated cells do not incise and lakes trap sediment. At 130 m (65 m: 98 %), after
  2 Myr, 90 % of Q ≥ 100 m³/s cells are still lake, and the cells with
  A ≥ 100 km² aggrade by a median 14 m. At 1 km they incise by a median
  57 m.
- Stream-power erosion per step is lower from the first step on (9.3, 4.0
  and 2.5 × 10⁹ m³ per step at 1 km, 260 m and 130 m), while threshold
  hillslope transport grows tenfold (0.15 → 1.6 × 10¹² m³ in total), because
  slopes above the 0.6 threshold only exist at fine spacing.

So with the current model, 2 Myr is not enough to integrate the drainage
through the pits that the native relief has at 130 m. Volumes and lake
statistics at any one resolution are not resolution-independent results.
This experiment does not decide why the volume per step itself scales
with the spacing; separating the lake effect from the one-cell channel
width of the stream-power law needs a run on terrain without closed
depressions.

## Reproducing

In `vendor/igor-renderer`:

```
# candidate sea-bordered regions (area, top, window, gap to other land)
cargo run --release --example landscape_lab -- islands --min-km2 15000 --max-km2 150000

# the runs (each writes island/k{k}-dt{dt}/)
cargo run --release --example landscape_lab -- run --x0 1548 --y0 607 --cols 23 --rows 21 \
  --scales 1,10,20,40,80,160 --dt-yr 10000 --out island
cargo run --release --example landscape_lab -- run --x0 1548 --y0 607 --cols 23 --rows 21 \
  --scales 10,40 --dt-yr 50000 --out island
cargo run --release --example landscape_lab -- run --x0 1548 --y0 607 --cols 23 --rows 21 \
  --scales 10,40 --dt-yr 2500 --out island

# tables on common 1.04 km cells against the finest run
cargo run --release --example landscape_lab -- compare --out island --common-k 10

# window at k = 1 against the planetary evolution
cargo run --release --example landscape_lab -- compare-global --x0 1548 --y0 607 --cols 23 --rows 21
cargo run --release --example landscape_lab -- compare-global --x0 1548 --y0 607 --cols 23 --rows 21 --flexure-m 0
```

Times on 4 cores: climate about 1 min per process, then 4 s (1 km), 17 s
(520 m), 85 s (260 m), 7 min (130 m), 27 min (65 m, 12 million cells)
for 200 steps. The evolution step is
mostly single-threaded, so separate processes per resolution use more
cores better than one process.

Each run directory holds `summary.json`, `steps.csv` (per-step budget,
lakes, volumes), `profile.csv` (largest river), `hillshade.png` (initial and
final, lakes and Q ≥ 10 m³/s), and the raw fields `initial.f32`,
`final.f32`, `cover.f32`, `discharge.f32`, `area.f32`, `marine.u8`,
`lake.u8`, `receiver.u32`, `catchment.u32` (little-endian, row-major,
`columns × rows`).

## Viewing a run in the client

```
cargo run --release -p world-client -- --planet geography --seed 42 \
  --terrain-deformation revised --hydrology off \
  --landscape-window island/k80-dt10000 \
  --latitude-deg -18.5 --longitude-deg 94.1 --view regional
```

Inside the window the terrain is the native terrain plus the run's
elevation change (bilinear between cell centres), so detail finer than
the run's spacing stays on top. Outside it the native terrain is used.

Use `--hydrology global` with the landscape window to load its final
hydrology and draw inland water. New runs export `hydrology.bin` directly.
For an older run such as `island-ch6`, first export the missing lake stages
and drainage-floor elevations once, using the same seed as the experiment:

```sh
cd vendor/igor-renderer
cargo run --release --locked --offline --example landscape_lab -- export-hydrology \
  --seed 42 --out island-ch6/k40-dt10000
cd ../..
cargo run --release --locked --offline -p world-client -- \
  --planet geography --seed 42 --terrain-deformation revised \
  --hydrology global --landscape-window vendor/igor-renderer/island-ch6/k40-dt10000 \
  --latitude-deg -18.5 --longitude-deg 94.1 --view regional
```

The export solves only the final missing hydrological state from the saved
terrain. It preserves the original river receivers and discharges for the
legacy window's rendered channels. See the [renderer's window hydrology
notes](../../vendor/igor-renderer/docs/grand-refactor-window-hydrology-rendering.md)
for the format and the rendering integration.

## Spatial subgrid channel experiment

> **Superseded.** The cell-local cubic curves, the `channel-baseline` model
> option, the curve section of `hydrology.bin` and the river carving have
> been removed. The `channel` model is centre-based again, and rivers are
> traced continuously on the evolved terrain; see [continuous river
> routing](../../vendor/igor-renderer/docs/continuous-rivers.md). Saved
> windows from this experiment still load: their curve section is ignored.
> The record below describes the removed model.

The `channel` model integrated the lengths and occupied areas of cell-local
cubic river curves, and its `hydrology.bin` supplied both terrain carving and
water ribbons.

From the repository root, run the three-step check and then the original k40
island experiment (200 steps, initial terrain sampled at k160).

```sh
cd vendor/igor-renderer
cargo run --release --locked --offline --example landscape_lab -- run \
  --x0 1548 --y0 607 --cols 23 --rows 21 --scales 10 \
  --years 30000 --dt-yr 10000 --model channel --out island-subgrid-short
cargo run --release --locked --offline --example landscape_lab -- run \
  --x0 1548 --y0 607 --cols 23 --rows 21 --scales 40 --initial-k 160 \
  --years 2000000 --dt-yr 10000 --model channel --out island-subgrid
cd ../..
cargo run --release --locked --offline -p world-client -- \
  --planet geography --seed 42 --terrain-deformation revised \
  --hydrology global --landscape-window vendor/igor-renderer/island-subgrid/k40-dt10000 \
  --latitude-deg -18.5 --longitude-deg 94.1 --view regional
```

### Validation on seed 42

The three-step k10 run and the 200-step k40 run completed. The k40 initial
height field is byte-identical to `island-ch6/k40-dt10000/initial.f32`.
The k40 channel geometry occupies 15,456,000 bytes for 772,800 cells at
20 bytes per cell. All 364,840 directed receiver connections passed corridor,
shared-boundary and junction validation.

| Test | k10 short | k40 full |
| --- | ---: | ---: |
| Simulated years | 30,000 | 2,000,000 |
| Maximum relative solid-volume residual | 3.85 × 10⁻¹³ | 2.75 × 10⁻¹² |
| Maximum relative grain-fraction residual | 1.14 × 10⁻¹⁴ | 8.19 × 10⁻¹⁴ |
| Final water-balance residual (m³/s) | −1.14 × 10⁻¹² | −1.44 × 10⁻¹¹ |
| Final maximum lake-balance residual (m³/s) | 0 | 0 |

The full evolution took about 361 seconds, excluding initial sampling and
climate preparation. The centre-based k40 reference had 3.980 km³ of bedrock
incision and 4,444 km² of newly emerged land. The spatial run had 4.066 km³
and 4,724 km² respectively. It used the same time steps, climate configuration,
initial terrain and channel-initiation area.

The full-window Vulkan integration test rendered 149 reaches with 30,452
adaptively sampled vertices. All 60,745 sampled land vertices and midpoints
were wet at the resolved bed. Lake entrances, outlets, sea connections and
streaming from aerial to close views (LOD 12–18) passed. The renderer's 317
unit tests, terrain's 40 unit tests and workspace all-targets check passed.
