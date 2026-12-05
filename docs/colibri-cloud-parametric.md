# Colibri independent parametric clouds V1

```sh
IGOR_CLOUD_TYPE=parametric IGOR_CLOUD_SEED=42 IGOR_CLOUD_STYLE=mediocris \
  ./run.sh --spawn palm-coast
```

This mode places one cloud 3.3 km ahead of Palm Coast. F6 toggles it. It evaluates generated coefficients on the GPU and shares the existing isolated-cloud renderer, including lighting, view integration, temporal resolve, and HDR composition. Disney is used only for the photographic comparison. The parametric density evaluator reads a coefficient buffer and the existing, procedurally generated, periodic turbulence tile.

## Physical motivation

- Surface heating can lift moist parcels. Expansion cools the parcels as they rise. Similar source parcels reach saturation at roughly the same height, so neighboring thermals can share a relatively flat lifting condensation level. In the model a short condensation ramp gates all of the connected lower masses in one locally horizontal plane. Stability above that level controls how far turrets can rise. [WMO International Cloud Atlas](https://cloudatlas.wmo.int/en/explanatory-remarks-and-special-clouds-cumulus.html) · [NOAA thermal-convection diagram](https://www.weather.gov/media/psr/Craft_AtmosphericMixing%20.pdf#page=14)
- Rising thermals carry condensed water into rounded caps. Cumulus simulations show circulation in and around those caps, with localized entrainment below and detrainment above. V1 represents this organization with offset trunks, shoulders, caps, and successive outward-growing billows. Greater convection favors taller dominant feeder masses. Nearby, weaker feeders retain lower shoulders. [The Role of the Toroidal Vortex in Cumulus Clouds’ Entrainment and Mixing](https://doi.org/10.1029/2023JD039493)
- Mixing with drier air evaporates condensate at the cloud interface. V1 raises the density threshold irregularly around the perimeter and leaves a low-density margin where there is still kernel support. Wind shear bends the lofted lobes more than the deck. During decay, the lower masses lose condensate at different rates and lift, exposing gaps between the surviving fragments. [Dynamics of the Cloud–Environment Interface in a Growing Cumulus Congestus](https://doi.org/10.1175/JAS-D-20-0386.1)

## Density field

In the cloud's tangent box, `q` has two horizontal coordinates in units of nominal width and one vertical coordinate in units of nominal height above the condensation level. Undo the horizontal displacement `s t (0.32 + 0.68 t)`, where `s` is the horizontal wind-shear vector and `t` is normalized altitude clamped to `0…1.15`. Each billow has center `c`, positive semiaxes `r`, tangent-plane yaw rotation `R`, and positive strength `w`.

```text
k_i(q) = w_i [max(0, 1 − |diag(1/r_i) R_iᵀ (q − c_i)|²)]²
M(q)   = Σ k_i(q)
σ(q)   = extinction × base_ramp × (1 − 0.50 × decay)
         × [smoothstep(0, 0.16, M − threshold) × interior + wisps]
```

Here `decay = smoothstep(0.69, 1, stage)`. The unperturbed threshold is `0.202 + 0.095 × decay`, with a lower limit of `0.11` after erosion. The base ramp spans `26 + 74 × decay` meters. The shared tile adds small height offsets to that ramp, threshold changes strongest near dilute edges, minor interior variation, and translucent boundary wisps. Turning it off leaves the kernel envelope, base, and time-dependent coefficients. Density is continuous, nonnegative, bounded, and identically zero outside the combined support or below the condensation ramp.

1. SplitMix64 chooses a bent feeder axis, its breadth, a wind direction, the dominant feeder, and offsets and strengths for each feeder. The broad deck, overlapping feet, asymmetric trunks and aprons, collars, and crowns form the macro structure. The normalized outline changes with feeder placement and relative strength as well as aspect ratio.
2. Each shoulder buds in a jittered set of azimuth sectors directed preferentially outward and upward. A seed-dependent subset buds again. Shrinking semiaxes, varied yaw, unequal parent strengths, and gaps in the branching pattern produce clustered meso structure. A depth of zero retains the entire macro structure.
3. Pack the ellipsoids and build a conservative 12³ index in unsheared cloud space. Cells contain compact ranges of primitive indices, including all ellipsoids whose support AABB overlaps that cell. A density lookup evaluates only its cell's kernels. The ray box conservatively includes shear over its full vertical range. Both camera and lighting rays use the same density evaluator.

An anisotropic Gaussian offers a smooth profile and a ray integral involving `erf`, but has infinite support. Truncation requires a taper or introduces an edge. The compact quadratic in the squared ellipsoidal radius has finite support and a zero first derivative at its boundary. Along a ray through an unsheared or linearly sheared ellipsoid, its restriction is a quartic between the two ray–ellipsoid intersections. The individual basis integrals can therefore be computed exactly from a polynomial antiderivative. The threshold, nonlinear shear, base ramp, and textured detail in the full model require additional treatment. A practical experiment would integrate the macro kernels for coarse shadow transport and quadrature-sample the residual near edges, where the full field differs most.

## Parameters

Defaults are `mediocris`, seed `42`, base `1250 m`, extinction `0.056 m⁻¹`, depth `3`, and microstructure on. Width and height set the authoring scale. Overlaps, gaps, age, and shear affect the visible dimensions.

| `IGOR_CLOUD_STYLE` | Width, m | Height, m | Convection | Major feeders | Spread | Shear | Erosion | Stage |
| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |
| `humilis` | 2850 | 870 | 0.26 | 5 | 1.03 | 0.045 | 0.76 | 0.56 |
| `mediocris` | 3200 | 1860 | 0.62 | 4 | 1.00 | 0.085 | 0.92 | 0.64 |
| `congestus` | 3750 | 3200 | 0.94 | 4 | 0.97 | 0.10 | 0.86 | 0.68 |
| `dissipating` | 3400 | 1500 | 0.41 | 5 | 1.10 | 0.22 | 1.46 | 0.96 |

| Environment variable | Range and effect |
| --- | --- |
| `IGOR_CLOUD_SEED` | Unsigned 64-bit seed. Selects the feeder layout, billow hierarchy, wind azimuth, and turbulence offset. |
| `IGOR_CLOUD_PARAM_WIDTH` | 500–9000 m horizontal size scale. |
| `IGOR_CLOUD_PARAM_HEIGHT` | 200–7500 m vertical size scale. |
| `IGOR_CLOUD_PARAM_CONVECTION` | 0–1. Higher values raise the turrets relative to the deck. |
| `IGOR_CLOUD_PARAM_MAJOR` | 2–8 feeder masses. |
| `IGOR_CLOUD_PARAM_SPREAD` | 0.38–1.18. Changes feeder spacing and the deck footprint. |
| `IGOR_CLOUD_PARAM_DEPTH` | 0–3 meso generations. |
| `IGOR_CLOUD_PARAM_BASE` | 200–8000 m nominal height above the planet radius. |
| `IGOR_CLOUD_PARAM_SHEAR` | −0.26–0.26 of nominal width at one nominal height. The sign reverses displacement along the seeded wind azimuth. |
| `IGOR_CLOUD_PARAM_EXTINCTION` | 0.001–0.18 m⁻¹. Condensate-to-extinction scale. |
| `IGOR_CLOUD_PARAM_EROSION` | 0–2. Threshold modulation near the boundary. |
| `IGOR_CLOUD_PARAM_STAGE` | 0–1. Early buildup, maximum development near 0.65, then partial evaporation. |
| `IGOR_CLOUD_PARAM_MICRO` | `0` disables the shared turbulence tile in density evaluation. `1` enables it. |

Numeric inputs are clamped to these ranges. Invalid inputs use the preset default. The shared controls `IGOR_CLOUD_RENDERER=v1|v2|reference`, `IGOR_CLOUD_RESOLUTION=full`, `IGOR_CLOUD_REFERENCE_STEPS`, `IGOR_CLOUD_REFERENCE_SUN_STEPS`, and `IGOR_CLOUD_DEBUG` retain their isolated-volume behavior. See [Cloud Rendering V2](colibri-cloud-rendering-v2.md) and [Disney reference renderer](colibri-cloud-disney.md).

## Planetary weather

Placement uses a planet-fixed basis and subtracts the floating-origin camera position in double precision before converting to the GPU transform. Seed and parameters are read once, and the index and coefficients are generated and uploaded once. Motion of the viewer does not change the cloud.

A future population can give each thermal a persistent planet-fixed ID and seed. Humidity can drive boundary erosion, liquid condensate can drive extinction, temperature and humidity can locate the lifting condensation level, convection can drive loft and development, stability can cap vertical growth, and wind can provide both anchor advection and a height-dependent shear vector. Continuous settings preserve the seeded topology and can interpolate centers, radii, and weights. Discrete feeder or hierarchy changes can fade corresponding weights from zero before pruning or replacing records. The current isolated mode uses authored inputs and requires no change to the Atmospheric Field data or simulation.

## Vulkan captures

- [Seven camera and lighting conditions](colibri-cloud-parametric/views.jpg), plus a frame during the close pass.
- [Twenty independent seeds](colibri-cloud-parametric/seeds.jpg), with five examples from each of the four families.
- [Five development stages](colibri-cloud-parametric/development.jpg) for the same seed and camera.
- [Macro, meso, and micro ablations](colibri-cloud-parametric/scales.jpg) from the side and during the close pass. The meso-only result retains the same major masses and adds visible shoulders and caps. The micro layer breaks up their outline and adds small changes in opacity.
- [Matched comparison with Disney quarter](colibri-cloud-parametric/comparison.jpg). The generated and Disney images use identical camera, sun, exposure, and scattering settings. The Disney column shows a Colibri render of the Walt Disney Animation Studios Cloud Data Set, © 2017 Disney Enterprises, Inc. The package credits Kevin Udy for the reference photograph. The comparison sheet is offered under CC BY-SA 3.0. [Official data set](https://www.disneyanimation.com/resources/clouds/) · [License](https://media.disneyanimation.com/uploads/production/data_set_asset/6/asset/License_Cloud.pdf)

The matched side and backlit views show an organized deck, several lobes, and a distinct top silhouette. Disney retains stronger depth between its smaller lobes and finer edge detail in the close pass. Direct sun washes out some of the parametric surface relief. Tall seeds can still have steep, dark faces, and the most evaporated seeds can read as a thin shroud from the side. The scale ablation shows that the fine texture still contributes substantially to the close-range appearance.

### Measurements

The 20-seed set generated **410–752 kernels** and used **62.8–112.3 KiB** per cloud, including the spatial index. Building the coefficients and index took **0.22–0.72 ms** on a Ryzen 7 5700X, with a median of **0.40 ms**. Seed 42 mediocris uses 446 kernels × 48 bytes = 21,408 coefficient bytes. The rest of its 69,984-byte GPU buffer consists of index ranges, packed indices, and five parameter vectors. The compact generator inputs are a seed and eleven numeric controls plus a microstructure toggle. The CPU retains the compiled records and an upload staging copy of comparable size.

The existing periodic turbulence tile uses **1,198,372 bytes (1.14 MiB)** including mips. It is shared independently of the shape, and generation took **83 ms** in the seed 42 run. The GPU also uses the existing atmospheric transmittance LUT and view/history buffers. Coefficient buffers incur allocator overhead beyond the reported binding size.

| Source | Density payload | GPU resource size |
| --- | ---: | ---: |
| Parametric seed 42 | 20.9 KiB of coefficients | 68.3 KiB indexed buffer binding plus shared turbulence tile |
| Disney quarter | 199.41 MiB of R16Float texels | 220 MiB Vulkan image requirement |
| Disney half | 1,580.39 MiB of R16Float texels | 1,716 MiB Vulkan image requirement |

Timings are medians of 20 Vulkan GPU timestamps on an AMD Radeon RX 6750 XT with RADV. The target was 666 × 360 and the cloud pass was 333 × 180. Values cover only the V2 cloud march, including its light rays. Geometry, coverage, and early termination differ between sources. The image allocation sizes are from the [Disney cloud benchmark](colibri-cloud-disney.md).

| Matched pose | Parametric seed 42, ms | Disney quarter, ms |
| --- | ---: | ---: |
| Ground | 46.60 | 10.85 |
| Side | 38.33 | 10.54 |
| Above | 24.87 | 8.97 |
| Close flyby | 16.34 | 7.72 |
| Direct sun | 27.10 | 8.71 |
| Backlit | 37.81 | 9.01 |
| Sunset | 28.95 | 9.21 |

In the separate side-view ablation, macro took 13.80 ms, macro and meso took 21.43 ms, and the complete field took 39.72 ms. The dissipating seed group was the most expensive at 54–82 ms from the side. Diffuse low-opacity volumes leave more of the view path active, and they make the cost of evaluating kernels and noise along the light rays more apparent. Direct density evaluation trades storage for GPU work at this stage.

### Reproduce

Run from the repository root. The [Disney setup](colibri-cloud-disney.md) supplies the separate benchmark volume.

```bash
export WGPU_BACKEND=vulkan IGOR_POINT_FOREST=0 CLOUD_CAPTURE_SIZE=666x360
export IGOR_CLOUD_DISNEY_DIR="$PWD/target/colibri-disney/volumes"

capture() {
  env CLOUD_CAPTURE_DIR="$PWD/target/colibri-parametric/$1" "${@:2}" \
    cargo test --release --locked --offline -p world-client \
      cloud_altitude_sweep -- --ignored --nocapture
}

capture views IGOR_CLOUD_TYPE=parametric IGOR_CLOUD_SEED=42
capture matched-parametric IGOR_CLOUD_TYPE=parametric IGOR_CLOUD_SEED=42 CLOUD_COMPARE=1
capture matched-disney IGOR_CLOUD_TYPE=disney IGOR_CLOUD_DISNEY_LOD=quarter CLOUD_COMPARE=1

for group in 'humilis 41 43 45 47 49' 'mediocris 42 44 46 48 50' \
             'congestus 51 53 55 57 59' 'dissipating 52 54 56 58 60'; do
  read -r -a items <<< "$group"
  for seed in "${items[@]:1}"; do
    capture "seeds/${items[0]}-$seed" IGOR_CLOUD_TYPE=parametric \
      IGOR_CLOUD_STYLE="${items[0]}" IGOR_CLOUD_SEED="$seed" CLOUD_CASE=side
  done
done
for stage in 0.12 0.40 0.64 0.84 0.97; do
  capture "stages/$stage" IGOR_CLOUD_TYPE=parametric \
    IGOR_CLOUD_PARAM_STAGE="$stage" CLOUD_CASE=side
done
capture macro IGOR_CLOUD_TYPE=parametric IGOR_CLOUD_PARAM_DEPTH=0 \
  IGOR_CLOUD_PARAM_MICRO=0 CLOUD_CASE=side,flyby
capture meso IGOR_CLOUD_TYPE=parametric IGOR_CLOUD_PARAM_MICRO=0 CLOUD_CASE=side,flyby
```

The standard `run.sh --spawn palm-coast` launch loaded and rendered the seed 42 field on Vulkan. Workspace all-target compilation and release regression tests passed, including the deterministic hierarchy and the indexed versus unindexed density tests. Vulkan captures also passed for parametric V1 and Reference, Disney quarter and half, LES, Atmospheric Field cumulus, and the legacy procedural density. The Khronos validation run completed and repeated the existing `VUID-StandaloneSpirv-None-10684` SPIR-V layout warning recorded in the Disney benchmark.

## Experimental analytic polynomial light transport

`IGOR_CLOUD_PARAM_ANALYTIC=0` (default) retains the original density, nonlinear shear, microstructure and sampled lighting without changes.

Two deliberately simplified comparison modes use the same additive field
`sigma = extinction * (1 - 0.50 * decay) * sum(k_i)` above the condensation
plane. They force zero shear and disable microstructure, omit the nonlinear
threshold and smooth base ramp, and therefore are **not** visually equivalent
to the authored cloud:

```sh
# Exact integration of individual kernels on solar/sky light paths
IGOR_CLOUD_TYPE=parametric IGOR_CLOUD_PARAM_ANALYTIC=1 ./run.sh --spawn palm-coast
# Same additive density, original numerical light quadrature
IGOR_CLOUD_TYPE=parametric IGOR_CLOUD_PARAM_ANALYTIC=2 ./run.sh --spawn palm-coast
```

The camera-ray marcher is unchanged in both modes. The analytic light path
uses a conservative grid DDA, restricting each kernel integral to its current
cell so overlapping index entries do not count twice. In transformed unit
ellipsoid coordinates a ray is e+v*t, with t in meters. Let t_c be its closest
approach, h=1-|e+v*t_c|², and H=sqrt(h/dot(v,v)). Within the chord the kernel is
w*h²*(1-u²)², u=(t-t_c)/H. Its antiderivative in u is
u - 2*u³/3 + u⁵/5. For numerical stability the shader evaluates the equivalent
centered expression over the clipped interval with midpoint u and half-width
d:

```text
I = w*h²*length * [(1-u²-d²/3)² + 4*u²*d²/3 + 4*d⁴/45]
```

The light depth is exact for this additive model up to floating-point rounding;
the renderer still approximates in-scattering and the camera integral.
In analytic mode the light diagnostic's tap count counts candidate kernel
integrations rather than point samples. CPU tests cover full and partial chords,
tangency, misses, interval splitting and dense midpoint comparison. GPU
compilation, validation, captures and timings of the new modes must be
verified on the target device before drawing performance conclusions.

## Experimental directional light prefix cache (SuperSorted prototype)

```sh
IGOR_CLOUD_TYPE=parametric IGOR_CLOUD_LIGHT_CACHE=1 ./run.sh --spawn palm-coast
```

This opt-in V2 path retains the complete authored field, including wind shear,
threshold, condensation ramp and the shared turbulence tile. It does not use
the simplified additive analytic modes (nonzero IGOR_CLOUD_PARAM_ANALYTIC
disables this cache).

Three light-aligned orthogonal lattices enclose the tangent box: sun, local
up, and normalized sun + 0.75 * local up. One GPU invocation owns one column
and computes a reverse trapezoidal prefix sum over its nodes. Each node stores
the accumulated optical thickness to the light-facing boundary. The original
V2 lighting code reads the three prefix volumes with hardware trilinear
interpolation instead of launching three numerical light-ray marches.
The existing camera marcher and transmission cutoff remain unchanged.
The optical-depth cache is a sampled approximation, not the exact polynomial
integral of the previous experiment. The analytic kernel code is retained.

- IGOR_CLOUD_LIGHT_CACHE_SIDE=64 (32–128): nodes per side, 3 * side^3 * 8
  bytes in one RGBA16Float 3D texture. 64 = 6 MiB, 96 = 20.25 MiB,
  128 = 48 MiB. Only R is used; RGBA16Float is a portable storage texture.
- IGOR_CLOUD_LIGHT_CACHE_ANGLE=1 (0.25–10 degrees): rebuild when the local
  sun moves by this angle, or on first use / box-size change.
- Camera movement does not invalidate this cache. This isolated authored
  cloud has immutable density; a future evolving population needs explicit
  morphology revisions in the cache key.
- Sky and broadened paths use the tangent up direction rather than per-point
  spherical up. The angular threshold and lattice spacing introduce additional
  error. A small lattice can miss fine shadow details.
- Cache build is one compute dispatch recorded before the cloud draw; it may
  cause a frame spike on rebuild. GPU diagnostics label it
  `cloud_light_prefix_build`; compare with `cloud_ray_march`. Diagnostic light
  taps now count three cached reads. V1, Reference and ordinary V2 remain
  available for comparison.

Validation requires target-device WESL compilation, Vulkan runs and matched
captures at several grid sizes. No measured speedup or visual equivalence
is claimed yet. The unit test covers oriented lattice containment.
