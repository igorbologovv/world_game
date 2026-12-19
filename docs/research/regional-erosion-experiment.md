# Regional hydraulic erosion

The corrected `coupled` algorithm (v2) is the default when erosion
iterations are requested. It uses the seed-42 20 km square and initial
10 m survey from the [regional water experiment](regional-surface-water-experiment.md).

```sh
cargo run --release --locked -p world-client -- \
  --planet geography --seed 42 --terrain-deformation legacy \
  --erosion-algorithm coupled --erosion-iterations 20 --erosion-time-scale 40 \
  --rainfall-multiplier 1.0 \
  --hydrology regional-water --view ground --eye-height-m 350 --tilt-deg -25 \
  --heading-deg 185 --latitude-deg 44.769527 --longitude-deg 140.130089
```

This view starts above a flowing channel near the region center. For the
whole survey use 44.759469°, 140.132351°, an eye height of 28000 m and a
−90° tilt. Select `--hydrology off` to see the same evolved bed dry. Omit
erosion iterations for the original legacy terrain or the original
regional-water experiment.

The older v1 model and caches remain available with
`--erosion-algorithm reference`. The two algorithms have different cache
namespaces and binary magic. Existing v1 caches are never loaded as v2.
`--rainfall-multiplier F` (default 1.0) scales all coupled rainfall
intensities, including spin-up and final drainage. Each multiplier has a
distinct cache namespace; existing unqualified v2 caches are reused at 1.0.

## Coupled integration

An initial four-hour rainfall spin-up establishes water on the native
surface. Corrected evolution cycles use representative eight-minute rain
and four-minute dry hydraulic windows. If the morphological Courant
condition splits a cycle, each subsequent substep recomputes water fluxes
on the updated bed. Thus the corrected cycle differs from the original
six-hour storms, and the time-scale multiplier remains a dimensionless
material-transport acceleration independent of hydraulic time.

The accepted sediment flux on each edge depends on upstream capacity,
erodibility and available material and downstream transport and
accommodation. Deposition can occupy the local water column or sheltered
low ground within the angle of repose; excess mobile material is retained
and limits further upstream supply. Incision uses the remaining slope
headroom of adjacent competent rock. Local gravity transfers relax only
unstable loose sediment and newly oversteepened bedrock, conserving solid
volume between neighboring cells. Original steep rock faces are protected
by their pre-existing slope. The solver advances with adaptive shared
substeps based on the fastest permitted material exchange; the actual
bed changes are the conservative divergence of accepted transfers.

Final drainage is evaluated using six hours of mild (2 mm/h) rainfall and
two dry hours. Corrected water meshes interpolate simulated hydraulic head
between wet cells and intersect the dry bank using its actual elevation.
They render at absolute hydraulic stages even at coarse terrain LODs, so
thin wet channels can be occluded by coarse terrain. No water geometry is
lifted to follow the filtered terrain in this mode.

## Validation

Full 10 m stability checkpoints at 4, 20 and 100 cycles use multiplier 40.
They are cached individually, and final drainage diagnostics on a clone
of the water state do not alter the ongoing evolution. Run the ignored
`validate_coupled_checkpoints` renderer test to regenerate these snapshots,
or `inspect_cached_coupled_checkpoints` to inspect the native grid,
coarsening errors, conservation and wet-component connectivity.

| Native-grid diagnostic | v1, 20 cycles | v2, 4 | v2, 20 | v2, 100 |
| --- | ---: | ---: | ---: | ---: |
| 99th percentile adjacent displacement difference (m) | 8.43 | 0.16 | 0.55 | 1.19 |
| Maximum adjacent displacement difference (m) | 44.58 | 2.06 | 7.34 | 15.31 |
| Cardinal pairs with displacement difference above 10 m | 54,059 | 0 | 0 | 153 |
| Maximum local pit contrast (m) | 22.24 | 1.11 | 5.88 | 10.35 |
| Maximum local mound contrast (m) | 29.34 | 1.61 | 2.59 | 8.68 |

The rare steep cuts at 100 cycles remain concentrated in channels; the
native 99th percentile adjacent difference is 1.19 m. V2 east-west and
north-south adjacent RMS differences are 0.28 m at 100 cycles. The
20/40 m area-average subgrid RMS differences are 0.19/0.27 m at that
checkpoint, measured against the actual 10 m displacement field. The
largest connected wet component contains 12,819, 13,171, and 14,897 cells
at 4, 20, and 100 cycles; the boundary-connected wet counts are 7,496,
8,295, and 12,939. Enclosed pools remain separate.

Native-grid water and solid volume residuals are within 0.00004 m³
and 0.000001 m³ respectively. Synthetic 100-cycle tests also exercise
rotated valleys and 5 m and 10 m spacing. The close 20-cycle Vulkan
inspection uses the corrected absolute hydraulic surfaces.
