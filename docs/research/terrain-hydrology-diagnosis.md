# Lakes, rivers and terrain morphology: root-cause diagnosis

Seed 42, `--terrain-deformation legacy --hydrology global`, branch
`experiment/mountain-coasts`. Investigation only: no production code was
changed. Every number below comes from the global hydrology cache
(`.igor-cache/global-hydrology/…-v1-r1024.bin`) or from targeted, temporary
diagnostics on the same 1024 × 2048 grid (10.4 km). The diagnostics were:

- **Priority flood from the ocean.** Fills every closed depression to its
  spill level. This gives the depression capacity, i.e. the largest area that
  could ever be lake.
- **Component counterfactuals.** The flood repeated with individual terrain
  terms removed or isolated.
- **Resolution windows.** 400 km windows sampled at 10.4, 2.6 and 0.65 km.
- **Fine lake checks.** Each lake re-sampled at 1 km to look for a lower
  spill path.
- **Original pipeline.** The original `world_game` bake re-evaluated on the
  same grid.

Paths are relative to the client root. `R/` stands for
`vendor/igor-renderer/src/planet_generation/`.

## Summary

| # | Cause | Status | Effect |
|---|---|---|---|
| 1 | Geographic closed basins are dry land at oceanic depth (down to −4,000 m) | Intentional choice in the port; unrealistic floor depth | 82 % of depression volume; catchments covering 38 % of land; most of the endorheic share |
| 2 | The legacy bake reads the new margin field as its old `shore` input | **Implementation defect** | Median land 3,978 m instead of ≈655 m; mountain gate open on 80 % of land instead of 7 %. Through the climate, R/P → 1 and lakes overflow everywhere |
| 3 | Relief is drainage-agnostic additive noise, and the port dropped the original drainage-conditioning step | Architectural | 17.9 % of non-closed land lies in closed depressions. No single band causes it, so no single band fixes it |
| 3a | Ridged bands have flat crests (no saddles) and form closed cells | Confirmed mathematically; partial driver | The 58 km ridge band quadruples depression volume on top of the bake |
| 4 | No outlet erosion | Intentional (hydrology spec) | Lowering sills by 200 m drains 31 % of overflowing-lake area; 1 km is needed to drain 78 % |
| 5 | Glacier ice becomes runoff | Mass-conserving; omissions only | 70 % of runoff. A consequence of cause 2, not a conversion bug |
| 6 | Hydrology grid too coarse | **Rejected** | Finer sampling *adds* closure (16 % → 35 % depressed) |

The lack of river development follows from causes 1–4. 82 % of grid cells
with Q ≥ 100 m³/s, and 92 % with Q ≥ 1,000 m³/s, lie inside lakes: the large
rivers exist, but they are chains of lakes. In addition, the global mode draws
lakes only and never draws rivers (`crates/world-terrain/src/orbital_geography/water.rs:320`).

## Terrain model as implemented

Legacy composition (`vendor/igor-renderer/src/planet_generation.rs:687-701`) adds the bake and
then the detail, only where `!marine && continentality > 0`. Closed basins
and marine beds keep the native baseline.

Bake (`R/multiscale/legacy.rs:26-40`), with `s = continentality / 32 km`:

```
z_bake = max(3600·s + I(s)·(850·fbm14 + 250), min(native, 8)) + B(x)·U(s)·9000·ridge_P(x)
I = smoothstep(0.008, 0.09, s),  U = smoothstep(0.055, 0.29, s)
ridge_P = Σ_k 0.56·0.47^k (1 − |Perlin(9·2.12^k·x)|)^4,  k = 0..5
```

Detail (`R/multiscale/legacy.rs:79-140`, `R/multiscale.rs:103-140`). Each
band is value noise `n ∈ [−1, 1]` on a lattice of the given size, faded
toward its mean beyond the sampling footprint:

| Band | Function | Amplitude | Measured σ on land |
|---|---|---|---|
| 58 km ridge (masked to mountain regions) | (1−\|n\|)³ | 3,900 m | 970 m |
| 91 km valleys | n | 1,180 m | 416 m |
| 21 km foothills | n | 440 m | 133 m |
| 9 km spurs, 2.8 km crags, 1.05 km "ravines" | (1−\|n\|)³, (1−\|n\|)⁴, (1−\|n\|)³ | 1,420 / 360 / 75 m | 328 m (combined) |
| bake plateau 3600·s | — | — | mean 2,481 m, σ 1,251 m |
| bake mountains | ridge_P | 9,000 m | mean 371 m, σ 880 m |

Mountain morphology at 10.4 km:
- Land elevation p5/p25/p50/p75/p95: −1,363 / 1,600 / 3,978 / 5,278 / 7,895 m.
- Local relief over about 50 km (5 × 5 cells), p10/p50/p90: 653 / 1,934 / 4,185 m.
- 63 % of land lies above 3 km. This is a continental plateau, not ranges
  separated by lowlands.

## 1. Closed basins at oceanic depth (hypothesis 5): confirmed, intentional, not ocean-connected

The geography keeps every negative uplift component not connected to the
main ocean as dry land:
- 166 such basins (`R/geography.rs:139-163`, "Never cut artificial
  channels").
- Their bed is `−depth·ease(−margin)` with `depth = 4,000 m`
  (`R/geography.rs:225`).
- Legacy composition leaves them on that baseline (`vendor/igor-renderer/src/planet_generation.rs:690`).

They cover 8.2 % of land.

| Variant | Depressed share of land | Volume |
|---|---|---|
| Full terrain | 29.2 % | 2.19 × 10¹⁶ m³ |
| Closed basins floored at 0 m | 29.2 % | 1.38 × 10¹⁶ m³ |
| Closed basins treated as sea (outlets) | 16.4 % | 3.96 × 10¹⁵ m³ |

- **Endorheic area.** Lakes in these basins have catchments of
  18.05 Mkm² (38 % of land). 54 % of all endorheic area drains into floors
  below sea level.
- **Lake area.** They hold only 1.84 Mkm² of the 8.42 Mkm² of lakes, so
  they explain the endorheic share far more than the lake coverage.
- **Ocean connection.** Their lowest barrier to the ocean has p10/p50/p90
  of 754 / 754 / 4,434 m, and they lie 200–1,570 km from the coast. These
  are not ocean-connected basins with a sliver of land in between.
- **Physical analogue.** In arid basins they behave like a desiccated
  Messinian Mediterranean: partly filled at −1.3 to −2.3 km. In wet ones
  they overflow at their rims.
- **Verdict.** A dry continental surface 4 km below sea level, hundreds of
  kilometres inland, has no isostatic support. The deepest real continental
  depressions are about −0.4 km. Real deep enclosed basins (the Caspian, the
  Black Sea) are water-filled seas. The basins are a legitimate geographic
  feature, but their oceanic floor depth is a modelling defect.

## 2. Wrong `shore` input domain (hypothesis 2): confirmed implementation defect

In the original `world_game`
(`git show 5e0fb12:crates/world-generation/src/lib.rs`, lines 133–152),
`shore = continental_fbm·0.82 + regional·0.18 − 0.028 + …` is a raw fbm
value. The port feeds it the new geography's margin instead. That margin is
normalized by `(v − sea)/(sea·margin_scale)` and clamped to [−1, 1]
(`R/geography.rs:139`). Both pipelines were evaluated on the same grid:

| | Original `world_game` | Current port |
|---|---|---|
| `shore` on land, p10 / p50 / p90 | 0.017 / 0.105 / 0.262 (max 0.78) | 0.12 / 0.82 / 1.00 (37 % of land clamped at 1) |
| Upland gate U fully open | 7 % of land | 80 % of land |
| Bake elevation p5 / p25 / p50 / p75 / p95 | 30 / 253 / 655 / 1,070 / 2,038 m | −1,363 / 1,600 / 3,978 / 5,278 / 7,895 m (full terrain) |

The extra elevation does not change the depression topology much: scaling all
relief uniformly leaves pits as pits. It does two other things:

**It controls the water balance through the climate.** Values are
area-weighted over land cells, using the cached per-cell climate bucket:

| Elevation | Share of land | P (mm/yr) | R (mm/yr) | R/P | Open-water E (mm/yr) |
|---|---|---|---|---|---|
| 0–1.5 km | 23 % | 714 | 396 | 0.55 | 1,071 |
| 1.5–3 km | 12 % | 1,010 | 726 | 0.72 | 829 |
| 3–4.5 km | 25 % | 816 | 755 | 0.93 | 417 |
| 4.5–6 km | 24 % | 722 | 718 | 1.00 | 194 |
| 6–9 km | 15 % | ~700 | ~700 | 1.00 | 58–118 |

- Above 3 km, runoff is close to precipitation and lakes cannot evaporate,
  so every depression in the highlands fills to its sill.
- The planet's runoff ratio is 0.84; Earth's is about 0.35–0.4.
- Hydrology lakes fill 61 % of the total depression capacity
  (8.42 of 13.8 Mkm²).
- 3,976 lakes overflow and 902 are terminal.

**It removes the regional gradient.**
- 37 % of land sits on the clamped plateau, where `3600·s` is flat. 30 % of
  that land is depressed, against 17–22 % on the coastal ramp.
- Removing the plateau term raises the depressed share of non-closed land
  from 17.9 % to 31.5 %. The plateau is the only drainage-guiding gradient
  in the model, and the clamp switches it off in the interior.

## 3. Drainage-agnostic relief and the lost conditioning step (hypotheses 1 and 6): architectural

### 3.1 No band dominates

All counterfactuals below treat the closed basins as outlets. Shares are of
non-closed land.

| Variant | Depressed | Depressions | Volume (m³) |
|---|---|---|---|
| Full terrain | 17.9 % | 4,438 | 3.96 × 10¹⁵ |
| Without bake relief / bake mountains / 58 km ridge | 19.5 / 19.7 / 17.3 % | 5,762 / 4,541 / 5,396 | 4.08 / 4.39 / 3.42 × 10¹⁵ |
| Without 91 km valleys / 21 km foothills / local bands | 19.4 / 17.2 / 22.0 % | 5,560 / 3,588 / 5,622 | 3.90 / 3.85 / 4.24 × 10¹⁵ |
| Plateau only | 2.9 % | 906 | 3.9 × 10¹⁴ |
| Bake only (plateau, relief, mountains) | 9.7 % | 3,761 | 7.8 × 10¹⁴ |
| Bake + 58 km ridge | 16.5 % | 3,799 | 3.25 × 10¹⁵ |
| Bake + 58 km ridge + 91 km valleys + 21 km foothills | 18.6 % | 5,133 | 3.86 × 10¹⁵ |

- **No single term drains the landscape.** Removing any one band changes
  the depressed share by −0.7 to +4 points. Bands mask one another's pits.
  Where a removal *raises* the share, that band was supplying slope that
  drained the others.
- **Cause: noise slopes exceed the regional gradient.** A band of
  amplitude σ and wavelength λ produces local slopes of about σ/(λ/2):

  | Band | Local slope |
  |---|---|
  | 9 km local bands | 73 m/km |
  | 58 km ridge | 33 m/km |
  | 21 km foothills | 13 m/km |
  | 91 km valleys | 9 m/km |
  | bake mountains (≈377 km lattice on R = 3,390 km) | 4.7 m/km |

  Against these, the plateau rises 3,600 m over a mean distance to the
  coast of 145 km. That is at most about 25 m/km on the coastal ramp, and
  zero on the clamped interior.
- **A monotone tilt does not help.** Replacing the plateau with a
  coast-distance ramp `3600·(1 − e^{−d/L})` increases closure (21.7 % at
  L = 300 km, 27.1 % at L = 1,000 km). No plausible tilt can out-slope
  the bands.

### 3.2 Ridged bands form closed cells with flat crests (hypothesis 1, confirmed)

For `r = (1 − |n|)^k`:
- **Flat crests.** r = 1 everywhere on the zero set {n = 0}. The crest of
  the 58 km band therefore has *constant* height A·mask: it has no saddles
  or cols.
- **Lows.** The lows sit at the extrema of n, which are the lattice points.
- **Closed cells.** Any path between lattice points of opposite sign must
  climb the full crest. Each connected same-sign cluster of n is a basin
  rimmed at full amplitude. In 2-D, the sign clusters of a symmetric field
  at threshold 0 sit at the percolation threshold, so all of them are
  finite. The result is a honeycomb.
- **Measured.** On a flat base the 58 km band alone closes 18 % of
  non-closed land (3.67 × 10¹⁵ m³). Added to the bake it quadruples
  depression volume (7.8 × 10¹⁴ → 3.25 × 10¹⁵ m³).
- **Scope.** Signed bands also close depressions: alone on a flat base they
  close 42–43 %, because any isotropic noise does. So the ridge is the
  strongest *volume* driver among the bands, not the only cause.
- **Small bands.** The 9 km spurs, the 2.8 km crags and the 1.05 km
  "ravines" are all crest-type functions. The band named `ravines`
  (`R/multiscale/legacy.rs:115`, `R/multiscale.rs:62`) builds ridges, not
  valleys. This is why closure grows with resolution (section 6).

### 3.3 What the port removed

The original pipeline never kept these depressions. It ran a global priority
flood:
- every pit routes to the ocean;
- only deep or large lakes are retained (`world-generation/src/hydrology.rs:310`);
- `lower_spillways` cuts the sills (`hydrology.rs:383`);
- channels are graded by 2.8–17 m (`river_generation.rs:326-334`).

All of this ran on the heightmap *before* saving it. The legacy port takes
the detail "with zero river and lake coverage" and drops the step. The
global hydrology, as specified, neither incises nor forces drainage. So the
raw noise topology now reaches the water model unmodified. This is the
architectural root cause behind hypotheses 1 and 6.

## 4. No outlet erosion (hypothesis 6): intentional, partial lever

| Max lake depth | <100 m | 100–500 m | 0.5–1.5 km | 1.5–4 km | >4 km |
|---|---|---|---|---|---|
| Share of lake area | 5 % | 14 % | 36 % | 31 % | 14 % |

Share of overflowing-lake area left if every sill were lowered:

| Sill lowered by | 50 m | 200 m | 1,000 m |
|---|---|---|---|
| Lake area remaining | 89 % | 69 % | 22 % |

The sills sit hundreds of metres to kilometres above their floors. Outlet
incision of Bonneville scale (≈100 m) would trim lakes but would not produce
an integrated network. That takes landscape-scale erosion (section 3), not a
hydrology option.

## 5. Glacier runoff (hypothesis 4): not a conversion defect

`ice = max(SWE − 2000 mm, 0)` leaves as runoff (`R/climate/water.rs:154`).
In steady state, glacier accumulation equals ice discharge, so this conserves
mass. The global closure is 3.7 × 10⁻¹⁰ m³/s.

| Flux | m³/s |
|---|---|
| Snowfall | 784,953 (68 % of precipitation) |
| Melt | 101,920 |
| Ice discharge | 683,031 (87 % of snowfall, 70 % of runoff) |

The size of the ice term follows from cause 2: there is so much land above
3 km. Two simplifications inflate it further:
- **No sublimation.** The snowpack only lowers PET by up to 70 %
  (`water.rs:157`) and never evaporates itself, so R/P = 1.00 above 4.5 km.
  Real cold deserts sublimate 10–50 % of their snowfall.
- **Ice is released in its accumulation cell,** not at the glacier
  terminus. This moves water spatially; it does not create water.

## 6. Grid resolution (hypothesis 3): rejected

Ten interior windows of 400 km each, flooded with the window boundary as
the outlet:

| Sampling | 10.4 km | 2.6 km | 0.65 km |
|---|---|---|---|
| Depressed share | 16 % | 27 % | 35 % |
| Mean fill depth | 101 m | 156 m | 201 m |

Forty mid-size lakes (300–30,000 km², floor above sea level) were resampled
at 1 km over 1.6 lake radii + 40 km:
- 36 of them are still closed at the floor (fill depth over 20 m).
- The coarse spill minus the fine lowest pass has p10/p50/p90 of
  −498 / −147 / +177 m. The fine pass is usually *higher*, because the
  crest-type sub-grid bands add rims.
- As a check on the method, the same windows at 10.4 km reproduce the
  coarse spill (median 0 m).

The 10.4 km grid misses no drainage corridors. Unfiltered sub-grid octaves of
the bake (σ 39 m) also change nothing (29.2 % → 29.2 %).

## Other checks

- **Hydrology numerics.** No defects found. There are no cycles, the water
  surface never rises downstream, spills match terrain crossings exactly,
  accumulation is exact, and global closure is 3.7 × 10⁻¹⁰ m³/s
  (validated on every build).
- **Rendering.**
  - Lake sheets follow coarse membership, clipped by the terrain. Finer
    terrain is *more* closed, so the rendering does not exaggerate
    coverage.
  - Rivers are not rendered in the global mode at all. Even if they were,
    82 % of large-river cells are lakes.
- **Network shape.**
  - 33 ocean catchments exceed 10⁵ km², and 326 exceed 10⁴ km².
  - The largest basin by area discharges 678 m³/s. The largest by
    discharge carries 15,022 m³/s.
  - The trunk of the largest basin is 15 cells long between lakes.

## Recommended solutions, in priority order

1. **Fix the legacy input domain (defect, cause 2).**
   - Give the bake an unclamped interior field. Either expose the
     unclamped margin `(v − sea)/(sea·margin_scale)` before the clamp at
     `R/geography.rs:139`, or use a coast-distance field.
   - Map it to the original `shore` distribution by CDF matching on land:
     `shore = F_orig⁻¹(F_new(s))`. This targets p50 ≈ 0.105 and
     p90 ≈ 0.26, and confines U to belts covering about 7 % of land.
   - Expected effects: median elevation about 0.6–1 km, warmer cells,
     R/P toward 0.4–0.6, many lakes turning terminal or dry, and a large
     drop in glacier discharge.
   - Measure the topology afterwards. Relative noise amplitude grows
     against the plateau gradient, so closure may rise even as lakes dry.
     Combine with solution 3.
2. **Give closed basins a continental floor or an explicit sea class
   (cause 1).**
   - Replace `−depth·ease(−margin)` for dry closed basins with a
     continental profile, e.g. `−D_c·ease(−margin)` with D_c ≈ 150–400 m.
     Alternatively, evaluate the legacy bake with a signed `shore` so the
     basins become shallow continental depressions.
   - Measured bound: this removes 37–82 % of the depression volume while
     keeping the basins legitimately endorheic.
   - If any basin should be a sea, classify it as an inland sea with its
     own level instead of dry land.
3. **Make the relief drainage-conditioned at generation time (cause 3).**
   This replaces the dropped original step, as terrain rather than water
   logic.
   - (a) Route the macro surface (plateau, bake, broad bands) once at about
     10 km: receivers and accumulation A.
   - (b) Either impose a steady-state stream-power profile along the
     receivers, `z_i = z_{rcv(i)} + (U/K)^{1/n}·A_i^{−m/n}·Δx_i` (one O(N)
     pass in receiver order; m/n ≈ 0.45), so every node drains by
     construction, or breach residual sills by least-cost paths, as
     `lower_spillways` did.
   - (c) Modulate the crest-type bands by a valley mask
     `V = exp(−d²/w(A)²)` with `w ∝ A^{0.5}`: `r' = r·(1 − V)`, plus a
     graded valley floor along the network.
   - Keep genuinely closed basins only where the climate says
     P < E_open.
4. **Break ridge continuity (cause 3a).**
   - Give ridged crests cols: `r·(1 − κ·m(x))`, with m a positive
     lower-frequency field, or derive ridges from a sparse ridge graph (the
     `Constructive` mode is the existing route).
   - Turn the `ravines` band into a real valley term restricted to V.
   - Interrupting the 58 km band alone is expected to remove most of its
     fourfold volume contribution. It will not drain the landscape without
     solution 3.
5. **Climate refinements (cause 5).**
   - Add snowpack and glacier sublimation, e.g. `E_s = α·PET` under snow,
     with α ≈ 0.1–0.3.
   - Route ice discharge to the first downstream cell with positive melt
     capacity.
   - Do this after solution 1; it changes the distribution of water more
     than the totals.
6. **Hydrology options (cause 4).**
   - Optional transient outlet incision only after solutions 1–4.
   - Keep the 10.4 km grid, since cause 6 was rejected.
   - Draw rivers in the global mode once lakes no longer drown the trunks.

**Validation targets** for any fix. Earth reference values are in
parentheses.
- Depression capacity: a few percent of land.
- Lake area: about 2 % of land (≈1.8 %).
- Endorheic area: about 20 % of land (≈18 %).
- Land runoff ratio: 0.35–0.5.
- Share of Q ≥ 100 m³/s cells inside lakes: well below 20 %.
- Median land elevation: under 1 km (≈0.8 km).

## Reproduction

The temporary diagnostic was an ignored test in a child module of
`multiscale::legacy`. It used the cache, `Planet::native_baseline` and the
private legacy noise functions. It was removed after the run and is not part
of this commit. Each pass completes in 12–13 s in release on the cached
hydrology.
