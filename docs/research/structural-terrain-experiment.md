# Structural terrain experiment

18 December 2026 · Phase 2 of the [terrain assessment](planetary-terrain-architecture.md)

Use the same seed, view and coordinates for both launches. The first target is a quiet interior site that received a large mountain in the reference. For a mountain belt about 217 km away, substitute `--latitude-deg 44.759469 --longitude-deg 140.132351` in both commands. Use `--view regional` to examine both areas together.

```sh
cargo run --release --locked -p world-client -- --planet geography --seed 42 --hydrology off --terrain-deformation multiscale --view aerial --latitude-deg 41.411966 --longitude-deg 138.059422

cargo run --release --locked -p world-client -- --planet geography --seed 42 --hydrology off --terrain-deformation structural --view aerial --latitude-deg 41.411966 --longitude-deg 138.059422
```

Both repositories use `experiment/mountain-coasts`. The client baseline is `d255605d396d7270ea67c89465ad2a8537f34da5`. The renderer baseline is `66613a377e6e48d355c3f93930e71c70a1d534d6` and the experimental renderer is `c38c14853baed376893bf7a9c358068487567dd0`. The [launcher](../../apps/world-client/src/ocean_planet.rs) still defaults to `multiscale` (v17). `structural` uses v18 for independent cached output. `ridges` retains v12.

## What changes

The [new displacement](../../vendor/igor-renderer/src/planet_generation/multiscale/structural.rs) reads the same regional uplift $U$, relief allowance $R$ and tangent moment used to prepare the existing ridge system. The native platform, uplift and background are unchanged. Before the dry-bed limiter, plain suppression and coastal composition, the inland contribution is

$$
M=H+\mu+A[(1-c)F+c],\qquad A=R\,q(55,240,b),
$$

where $q$ is clamped quintic smoothstep, $b$ is platform plus uplift and $H$ contains the signed hills. The original low-elevation dunes and coastal hills still apply separately.

- **Regional mean.** $\mu=1174.8577\,q(0,1200,U)\,q(0,1200,R)$ metres. The coefficient is the fully filtered expectation of the former positive terms. Both structural signals must support a high mean. This empirical choice keeps strong regions close to their reference means and leaves the existing uplift of quiet plateaus intact.
- **Shared relief.** $F$ mixes the 58, 9, 2.8 and 1.05 km bands with weights 0.46, 0.40, 0.11 and 0.03. Each uses $(r-\bar r)/(1-\bar r)$ with the reference filter mean. The two largest bands average along the regional axis at zero and ±0.45 cell offsets with weights 0.4, 0.3 and 0.3. Offsets shrink as the moment weakens. Changing the sign of the axis gives the same result.
- **Crests.** $c=P/(P+A)$ for positive $A$. The existing indexed, rock-conditioned ridge profiles supply nonnegative excess $P$ above the bed with hills and regional mean. The profile query fades out from 30 to 60.9 km footprint. Since $|F|\le1$ and $0\le c\le1$, departures from $H+\mu$ stay within $A$. A zero allowance skips the mountain calculation. The bound applies to the mountain residual, not the entire elevation.
- **Rolling terrain.** The 91 and 21 km signed coefficients fall from 1,180 and 440 m to 230 and 175 m. The 5 km and smaller signed bands retain their coefficients and phases. The six signed bands together have a 554.7 m absolute bound. No new fine detail is introduced.

## Paired numerical results

The release CPU probes followed Sections 11–16 and 25 of the assessment with hydrology absent. Seeds 42, 1 and 73 contributed 32,768 equal-area directions each. All 67,193 marine surface samples matched exactly at zero footprint. The two modes agreed on marine membership and coastal diagnostics. On the 31,111 non-marine centers, reference elevations, mountain contributions, continentality, uplift, relief and background matched the saved pre-experiment values exactly. Dry nonpositive-margin centers retained their beds. The existing coastal blend can carry changed inland heights into the outer dry part of the coastal band.

The 12,404 interior centers have saturated continentality and no coastal diagnostic. Quiet means $R<100$ m (7,122 sites), strong means $R>800$ m (1,746). Lowlands are the same 5,630 positive-margin sites selected by reference height from 0 to 200 m. Here $M$ in the measurements is the reported `mountain_m`, which includes signed hills. $D_l$ measures departure from a straight grade at half-span $l$. Positive $J_l$ favors steeper slopes across the range.

| Measurement | Multiscale | Structural |
|---|---:|---:|
| Interior correlation of $M$ with $R$ | −0.023 | +0.826 |
| Quiet sites with $M>1000$ m | 45.87% | 0.00% |
| Strong sites with $M>1000$ m | 43.93% | 49.03% |
| Mean elevation, quiet | 1,835 m | 673 m |
| Mean elevation, intermediate allowance | 2,617 m | 1,644 m |
| Mean elevation, strong | 3,206 m | 3,083 m |
| Median one-metre grade, quiet | 16.29% | 6.27% |
| Median one-metre grade, strong | 16.98% | 15.23% |
| Median $D_{1024}$, quiet | 48.92 m | 13.86 m |
| Median $D_{1024}$, strong | 57.41 m | 57.81 m |
| Median $D_{1024}$, matched lowlands | 5.82 m | 6.16 m |
| Strong $J_{4096}$ | +0.053 | +0.155 |
| Strong elevation, 95th percentile | 5,912 m | 4,717 m |

The first trial reserved part of $R$ for the mean and reduced strong-region mean elevation to 2,831 m. Separating the mean from the bounded residual recovered about 252 m. The selected model still lowers the upper tail and reduces quiet-region relief at kilometre scales. Interior mean elevation falls from 2,251 to 1,289 m. No attempt was made to preserve the global sum of the former independent mountains. The gates are experimental and have no calibration against geological history.

On the original seed-42 lowland walks, median detrended RMS over eight one-metre samples changed from 1.06 to 1.15 mm. Over 500 samples it changed from 1.08 to 1.13 m. Quiet interior walks changed from 2.18 to 1.73 m over 500 samples. These measurements do not establish visual quality, drainage stability or climate equivalence. Climate and weather code are unchanged. Systems that consume changed elevations may produce different results.

## Sampling cost

Single-thread release CPU times on a Ryzen 7 5700X, in microseconds per query. Each entry is the median of seven passes after one warm-up, alternating mode order. The mixed sample uses 32,256 points per pass on the original seed-42 walks. The separate interior runs repeat each set of seed-42 centers twelve times per pass.

| Query and footprint | Multiscale | Structural |
|---|---:|---:|
| Mixed height, 2.6 m | 2.156 | 2.216 |
| Mixed height with normal, 2.6 m | 10.422 | 10.715 |
| Quiet height, 2.6 m | 3.202 | 3.306 |
| Strong height, 2.6 m | 3.227 | 3.753 |
| Strong height, 4,096 m | 2.680 | 3.275 |
| Strong height, 21,184 m | 2.187 | 3.159 |

The mixed-track increase was about 2.8%. Ridge profile searches and oriented sampling make mountain queries more expensive, especially as the profile search radius grows with footprint. No new persistent spatial index or terrain cache is required. These are warm query timings. They exclude planet preparation, streaming, rendering and frame scheduling.

Run the bounded-allocation and seed-42 terrain regression checks with

```sh
cargo test --release --locked --offline --manifest-path vendor/igor-renderer/Cargo.toml --lib structural_
```
