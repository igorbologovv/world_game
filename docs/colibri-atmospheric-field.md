# Colibri Atmospheric Field V1

The atmospheric field is the default volumetric cloud source. It runs in
`world-terrain` and uses the same planet-fixed coordinates as the terrain,
ocean, sun, and floating origin. The weather simulation has no input from a
camera or a player. F6 still cycles volumetric clouds, the older spherical
cloud material, and clear sky.

## Mathematical representation

The background climate uses real Cartesian spherical harmonics through degree
two. Each active mode has coefficients for temperature, pressure, vapor, and
condensate. The forcing combines a latitudinal climate with a truncated
harmonic projection of solar illumination. Pressure gradients combine with
latitude-dependent circulation around the planet's rotation axis. Values
and tangent gradients of the basis are precomputed at the regional nodes.
Changing the solar direction updates the coefficients through a thermal
relaxation.

The regional partition is a warped cube sphere using the terrain projection's
correction factor. Each quadrilateral region is a bilinear finite element.
The four nodal coefficients, including the ones shared through cube edges
and corners, reconstruct a common thermodynamic field
`F(p,t) = (T, P, vapor, condensate)` and the Cartesian velocity field
`V(p,t)`. Shared nodes and edge basis functions give continuous values
across the sphere, including at the poles. Derivatives can vary between
elements. Altitude is evaluated analytically with a 6.2 K/km lapse rate,
an 8.35 km pressure scale height, decaying vapor, and compact liquid and ice
profiles. Velocity has a tangent horizontal component, modest vertical
shear, and vertical motion proportional to the liquid profile and regional
uplift. GPU rendering uses a textured approximation to these vertical
profiles.

Connectivity, tangent edge differences, spherical lumped areas, and dual-edge
widths are built at startup. The regional step moves vapor, liquid, and ice
across each connected edge with a first-order upwind flux. Both endpoints
gather the same signed flux, preserving each phase's area-weighted inventory
during transport to floating-point tolerance. Substeps bound the advective
Courant number. Temperature and pressure use relaxed prognostic updates.
The solver approximates mixing ratios using surface area as the column mass
weight.

The surface coupling samples baked terrain and hydrology at startup. Ocean,
lake, and river moisture influence evaporation. Land and water have different
heating and cooling responses. Flow up the terrain gradient and low-level
convergence cool lifted air and promote condensation once vapor exceeds a
temperature- and pressure-dependent saturation estimate. Cloud water can
evaporate, freeze into upper-level condensate, or leave the atmosphere through
a precipitation sink. Dry seeded variations in the initial thermodynamic
field and spatially varying surface forcing give the weather structure.
The scheme assumes a fixed reference atmosphere and uses parameterized
convection, precipitation, and radiation.

## Scheduling and rendering

The CPU advances the global and regional states at separate fixed intervals.
It interpolates the last two regional states when it publishes a compact
cloud snapshot. Independent per-vertex and per-edge work is parallelized on
Bevy's compute task pool. The weather clock scale changes the rate of air
motion and thermodynamic evolution. Solar direction comes from the existing
celestial clock, including the scripted presentation override.

The GPU reconstructs four cloud profile parameters and an advected detail
displacement into each cache endpoint. An 8×8 workgroup gathers four nodal
coefficients per base texel. Each endpoint tracks its previous coefficient
snapshot and only rewrites tiles with a changed dependency. Dirty tiles
propagate into filtered mip levels. Weighting cloud base, thickness and
detail displacement by condensate keeps dry tiles reusable and makes the
mip filter respect the cloudy part of each footprint. The renderer interpolates endpoints
over a cache interval, reuses both across frames, and chooses a mip based on
the sample footprint. There is no camera-triggered weather rebuild or GPU
readback. The distance-dependent detail uses the existing filtered 3D noise
texture in planet-fixed coordinates, with displacement transported by the
regional wind. The volumetric march and its shadow taps share the same
density source. The existing atmospheric lighting, self-shadowing, temporal
resolve, and depth-aware HDR compositor remain in the render path.

By default the renderer marches every frame. A configured march limit
reuses the last resolved march between updates. Camera motion, projection
changes, lighting changes, and camera cuts trigger a fresh march to keep
reused results aligned with the scene.

## Launch settings

```sh
./run.sh --spawn palm-coast
IGOR_CLOUD_SOURCE=procedural ./run.sh --spawn palm-coast
IGOR_CLOUD_DNA=1 ./run.sh --spawn palm-coast
```

`IGOR_CLOUD_SOURCE=procedural` selects the previous procedural volumetric
density source. `IGOR_CLOUD_DNA=1` takes precedence and keeps the previous
DNA profiles, including `IGOR_CLOUD_PROFILE=bank` and `humilis`.
`IGOR_CLOUD_TYPE=cumulus` selects the [Cumulus humilis morphology](colibri-cloud-morphology.md) driven by the atmospheric field.

| Variable | Default | Range and effect |
| --- | ---: | --- |
| `IGOR_ATMOS_GLOBAL_HZ` | 0.5 | 0.1–10 Hz for climate coefficients |
| `IGOR_ATMOS_REGIONAL_HZ` | 2 | 0.25–30 Hz for regional coefficients |
| `IGOR_ATMOS_CACHE_HZ` | 4 | 0.25–30 Hz for reconstruction snapshots |
| `IGOR_ATMOS_RENDER_HZ` | 0 | 0 marches every frame. Values up to 240 target a separate march rate for a stationary view |
| `IGOR_ATMOS_REGION_SIDE` | 48 | 8–128 quadrilaterals per side of each cube face |
| `IGOR_ATMOS_BASIS_DEGREE` | 2 | 1 uses four modes. 2 uses nine modes |
| `IGOR_ATMOS_CACHE_SIDE` | 128 | 32–512 texels per cube face, rounded up to a power of two |
| `IGOR_ATMOS_TIME_SCALE` | 8 | 0–120 weather seconds per elapsed second. 0 freezes the weather |
| `IGOR_ATMOS_SEED` | 19 | Unsigned 32-bit initialization seed |

At the defaults there are 13,824 regions and 13,826 shared nodes. The
three CPU coefficient arrays and two climate endpoints use about 1.90 MiB.
Grid topology, derivatives, static surfaces, CPU snapshots, and flux scratch
are separate from coefficient memory. A GPU endpoint has two six-face
RGBA16F cubemaps with mip chains, so the two endpoints use about 4 MiB at
128². Meshes, shape noise, staging buffers, and cloud render targets are
separate. Cache texture memory scales quadratically with cache side.

## Diagnostics and verification

With `IGOR_GPU_PROFILE=1`, Bevy reports
`render/atmospheric_field_reconstruction/elapsed_gpu` on cache updates and
`render/atmospheric_cloud_rendering/elapsed_gpu` for the volumetric cloud
passes. GPU timings require a timestamp-capable adapter. CPU diagnostics are
`atmosphere/global_cpu_ms` and `atmosphere/regional_cpu_ms`.
`atmosphere/coefficient_bytes` and `atmosphere/cache_bytes` report the
memory described above. `atmosphere/active_regions` counts all enabled
regions, `atmosphere/updated_regions` counts regions advanced in the
current frame, and `atmosphere/cache_reuse_ratio` is the accumulated
fraction of base tiles reused across cache requests. A tick that updates
several regional substeps counts each affected region once.

```sh
cargo check --locked --offline --workspace --all-targets
cargo test --release --locked --offline --workspace
WGPU_BACKEND=vulkan CLOUD_CAPTURE_DIR=target/atmospheric-sweep \
  cargo test --release --locked --offline -p world-client cloud_altitude_sweep -- --ignored --nocapture
```

The tests cover welded edge, corner and pole continuity, conservative moisture
transport across faces, weather development, deterministic initialization,
view independence, and cache tile invalidation. The Vulkan sweep exercises
the reconstruction, cloud composition, and the same camera poses from the
surface through orbit.
