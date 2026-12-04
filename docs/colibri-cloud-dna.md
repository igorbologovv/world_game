# Colibri Cloud DNA — isolated experiment

Branch: experiment/colibri-cloud-dna, forked from d684a4a.
The default renderer now uses [Colibri Atmospheric Field V1](colibri-atmospheric-field.md).
Select the original procedural cloud density with:
```sh
IGOR_CLOUD_SOURCE=procedural ./run.sh
```
Enable one analytic test cloud (the procedural global deck is replaced for
this experiment, not overlaid):
```sh
IGOR_CLOUD_DNA=1 ./run.sh
```
The cloud is anchored about 5.5 km ahead of the initial camera's horizontal
look direction at ~2.35 km altitude; look up if at ground level. It advects
with the existing wind and is not recreated when the camera moves. F6 retains
the existing cloud/legacy/clear modes; restart to re-anchor the test cloud.
The branch does not modify ocean, vegetation, terrain or the original march shader.

## Implementation
- Eight groups, each a core, five medium billows, six smaller billows.
- Compact truncated Gaussian extinction with a 3.5 sigma support.
- Bounding-sphere group rejection and moment-matched distant Gaussian LOD.
- Analytic Beer-Lambert optical-depth integrals along each intersected ray
  (erf polynomial approximation). Overlap uses additive optical depth.
- Twelve ordered depth bins, with scattering source approximated per overlap
  interval. This is not exact radiative transfer; it avoids a uniform density
  march but still discretizes lighting and front-to-back composition.
- Camera-independent CPU cache of external optical depth and a local gradient
  for each lobe; refreshed when solar direction changes by approximately one
  degree. Exact local analytic self attenuation in the shader. Approximate
  higher-order scattering and existing atmosphere LUT, temporal resolve and
  depth-aware composite. Cache coefficients occupy ~5 KiB; the existing cloud
  render targets and original texture fields are still allocated.
- Existing GPU diagnostics label cloud_dna_integrate (compare cloud_ray_march),
  cloud_temporal_resolve and cloud_depth_aware_composite.
- CPU tests compare analytic integration to numerical quadrature and check
  group bounds and finite cache coefficients.

This is deliberately one cloud, not a global weather solution. It has no
fluid simulation or evolving condensation/evaporation yet, and no claim of
speedup or photorealism until tested. Gaussian smoothing and approximate
local shadow gradients can produce soft/incorrect internal lighting.
For a meaningful A/B compare the same camera pose, sun and resolution; the
original global cloud deck and one experimental cloud have different coverage.
Unit tests: cargo test -p world-terrain clouds::volumetric::dna --lib
GPU and compilation validation must be done on a Rust/Vulkan machine.

## Compact cumulus V2
The first Gaussian experiment looked like fog. This version replaces Gaussian
density with a flat condensed core (64% radius) and compact smooth polynomial
edge, increases detail to 224 billows (8 groups of 28), and builds an overlapping
cumulus tower with a low shared base. The shell's polynomial ray integral is
evaluated by four-point Gaussian quadrature, exact for its degree-six pieces
apart from floating-point error. It does not sample a regular density march.
The 24 ordered lighting intervals approximate scattering with a front-weighted
source, tighter hierarchy bounds and eight cached directional shadow probes
per lobe. The shadow cache remains independent of camera motion. Uniform size
is 14992 bytes, within a 16 KiB minimum uniform binding limit. All coefficients
are generated once, no external assets required. The old global cloud path is
unchanged. Day/night and atmosphere are still handled by the existing renderer.
No claim of photorealism or measured speed until Vulkan testing.

## V3: continuous turbulent deformation
The compact V2 billows looked like smooth marshmallows. V3 bends the
coordinates through a shared advected 3D field, using the existing filtered
shape texture at three spatial scales (1440, 440 and 152 m texture periods).
The maximum displacement is conservatively bounded by 132 m. The traversal
expands all relevant bounding spheres by that amount. Each of the 24 ordered
ray intervals uses a linear approximation of the deformation between shared
endpoints, with analytic compact-kernel integration and a correction for
warped path length. Optical density is also modulated by coherent erosion.
Only 25 turbulence evaluations per intersecting ray, shared across all
224 lobes. The old CPU sunlight cache remains an approximation of the
undeformed skeleton; local self attenuation is computed at the warped point.
The finest spatial frequencies can be undersampled by the 24 depth intervals.
No additional textures, uniform fields or lobe count. This is a visual and
performance experiment; shader compilation and GPU validation remain pending.

## V4: flattened asymmetric cumulus
Broadens the recipe and lowers the towers. The density now fades across a
shared, gently irregular condensation floor. Increases the three warp
amplitudes from 48/18/7 m to 110/44/16 m, with a conservative 300 m bound.
The lobe count and interval count remain unchanged. The stronger deformation
can increase candidate intersection work; the coarse sunlight cache remains
an approximation and does not include the new floor. Visual/GPU validation
pending. Uniform payload: 15024 bytes.

## V5: fragmented convective bank
Replaces the centered silhouette with three connected tall cells on one side,
a lower saddle, an offset secondary bank and two weaker outlying fragments.
Vary local condensation and add wind shear to medium lobes; some fine lobes
are displaced and dilute. Coherent dry-air entrainment cuts density channels,
with small-scale erosion concentrated around their edges. The mask can drive
density to zero. Existing 224 billows, 24 integration intervals, bounds and
textures retained. Empty warped intervals skip integration. The lighting
cache still approximates the undeformed skeleton. No changes to camera,
ocean, vegetation, atmosphere or the old global cloud path. Compilation and
visual validation pending; detached appearance varies by view.

## V6: atmospheric scale
Anchor at 13.5 km surface distance and a 3 km condensation altitude. Apply
a true affine scale of 2x tangent to the planet and 1.4x radially to the
entire V5 recipe, including detached lobes and turbulence. Transform camera
and sunlight rays into recipe coordinates; correct integrated extinction
for physical path length, retain physical scene depth and atmospheric
perspective. Reduce peak extinction by 0.65 to compensate for the longer
paths. Desaturate ambient illumination and soften internal shadow contrast.
The lobe count, uniform size and 24 integration intervals stay unchanged.
The CPU shadow cache remains approximate with respect to turbulent erosion.
GPU and Rust validation pending. Only the experimental cloud path changes.

## Fair-weather cumulus profile
`IGOR_CLOUD_DNA=1 ./run.sh` now spawns eight independent small clouds of
different radii and condensation heights (roughly 1.7–2.1 km base, depending
on group). Each cloud has 28 shared-hierarchy billows, plus its coarse LOD.
A dedicated shader uses smaller turbulence scales, gentler erosion and
separate condensation floors. It sorts and merges intersected group spans,
integrates only those spans, and composites front to back without marching
empty sky between clouds. The 224 fine billow / 8 coarse group uniform
payload is unchanged. The CPU cache uses unscaled light rays for this profile.
Run `IGOR_CLOUD_DNA=1 IGOR_CLOUD_PROFILE=bank ./run.sh` for the preserved
V6 bank (original shader unchanged), or `./run.sh` for legacy global clouds.
This is a fixed test cluster around the initial camera, not planet-wide weather.
Cloud bases and lighting are artistic approximations; compilation, visual
quality and GPU timings require local verification.

## Cumulus V2: distinct convective cells
Each fair-weather cloud uses three unequal cores, nine shoulders and sixteen
small billows with different aspect ratios, orientations and optical density.
Stronger turbulent deformation and dry-air erosion; approximate dominant-core
solar attenuation combined with the existing cache using max rather than
double counting. Reduce artificial radial edge lighting. Total 224 fine
billows, 24 intervals and uniform allocation unchanged. V6 bank profile
and shader unchanged. Compilation and GPU validation pending.

## Cumulus humilis: actual oblate density primitives
The fair-weather profile now grows three shallow condensation-bed cores,
nine raised shoulders and sixteen edge billows. Horizontal radii are
stored as before; properties.z stores the vertical/horizontal radius ratio.
Main cores use roughly 0.16–0.35; shoulders and small lobes have somewhat
rounder profiles. The same compact polynomial density is integrated by
transforming rays into the ellipsoid metric, including the physical path
length correction. CPU external shadows, GPU self shadows, dominant-core
estimates and coarse LOD mass/variance account for the ellipsoid shape.
The vertical warp is reduced and the floor evaluated at the actual lobe
interval midpoint, rather than at an unrelated slice midpoint. Existing
224 detailed primitives and uniform allocation retained. V6 bank generation
and shader retain their spherical kernel and previous parameters. The
condensation-floor attenuation and turbulence still approximate scattering.
CPU tests added for directional optical thickness and metric inversion;
Rust/Vulkan compilation and visual validation pending.

## 160-cloud fractured humilis field
Default DNA mode now generates 160 cloud groups (20 weather tiles of eight),
with 28 fine oblate billows per group and a coarse ellipsoid, totaling 4480
fine primitives. Deterministic jittered positions over roughly 60 x 50 km,
variable moisture, growth stage, size, thickness, real gaps and dilute wisps.
A storage buffer replaces the small uniform for this profile only
(302448 bytes of vec4 coefficients and caches). Local coordinates reduce
planet-scale cancellation. Tiles, group bounds, vertical slabs and individual
lobes are culled; sorted intersected spans skip empty sky. The bounded
24-span scratch list falls back to a conservative union on overflow.
Shared three-dimensional noise has true zero-density channels, stronger
warping, and stage-dependent erosion. Light cache is per cloud and omits
inter-cloud shadows; it refreshes only on solar direction changes.
The field is fixed at startup, not planet-wide streaming. No claim of
speed or visual quality until local Vulkan testing.
`IGOR_CLOUD_DNA=1 IGOR_CLOUD_PROFILE=humilis ./run.sh` preserves the old eight
clouds, and `IGOR_CLOUD_DNA=1 IGOR_CLOUD_PROFILE=bank ./run.sh` preserves V6.
Legacy clouds are unchanged. Rust compilation and shader validation pending.

Storage compatibility fix: use a fixed-size ShaderType layout for the binding
and pack the heap-backed CPU data into a persistent raw storage buffer.
The GPU record count and offsets are unchanged (18900 vec4 records plus
three header vectors, 302448 bytes). No runtime-sized ShaderType attribute.
Local compilation and shader validation remain pending.
