# Regional surface water on legacy terrain

Launch the seed-42 regional experiment from the workspace root.

```sh
cargo run --release --locked -p world-client -- \
  --planet geography --seed 42 --terrain-deformation legacy \
  --hydrology regional-water --view ground --eye-height-m 28000 \
  --latitude-deg 44.759469 --longitude-deg 140.132351 --tilt-deg -90
```

The camera starts 28 km above the center of the survey. Use the existing
flight controls to inspect individual valleys. `--hydrology off` displays
the same legacy bed without the regional water.

## Survey and integration

The fixed 20 × 20 km tangent-plane survey contains 2,000 × 2,000
cell centers spaced 10 m apart. The bed comes from the authoritative,
zero-footprint legacy height query. Sampled elevations range from
3,851.6 m to 5,839.3 m. Each cell has a planar area of 100 m². Projection
to the reference sphere introduces a negligible area difference over
this regional extent.

A uniform 12 mm/h rainfall event runs for 12 hours from a dry initial state,
with 1,440 explicit 30-second steps. The solver is a simplified diffusive
storage-cell model. For each of eight neighbors, its requested transfer is
the positive difference in hydraulic head (bed plus stored water depth)
times 0.16 for cardinal links or 0.04 for diagonal links. The symmetric
nine-point stencil has isotropic leading-order diffusion and bounded
coefficients. The total outgoing transfer is limited to 80% of the donor's
available water. Transfers use the same value at the donor and receiver,
so they cancel in the global mass ledger. A one-cell exterior halo samples
the real neighboring terrain and has zero water depth, allowing free outflow.
The model permits local accumulation, splitting and overflow. It contains
no infiltration, evaporation, erosion or sediment transport.

The saved snapshot contains the native elevation, final water depth,
time-integrated outgoing discharge in m³, and normalized time-integrated
east/north flow direction per cell. The renderer clips water triangles
from the actual depth field at a 3 cm display threshold. It preserves
absolute simulated stages at resolved terrain LODs. At coarse LODs the wet
footprint is displayed at its simulated depth over the filtered terrain,
using the existing river-water approach to keep narrow streams visible.
The cached field retains the full water depth, including the thin rainfall
film. Neither the simulation nor its rendering changes terrain elevations.

## Cache and verification

The client loads or creates the 128 MB snapshot under
`.igor-cache/regional-water/`. Its name identifies the legacy terrain
generation, planet parameters and simulation version. The cache is ignored
by Git. The simulation can also be prepared independently of the game:

```sh
cargo test --manifest-path vendor/igor-renderer/Cargo.toml --release --lib \
  planet_generation::surface_water::tests::prepare_regional_cache -- --ignored --nocapture
```

The complete run gives the following volume ledger (m³).

| Rainfall | Boundary outflow | Stored water | Residual |
| ---: | ---: | ---: | ---: |
| 57,600,000 | 4,388,749.314598 | 53,211,250.685396 | 0.000006 |

Maximum final depth is 19.281 m. The headless integration check also verifies
the sampled bed against the legacy provider and an identical cache reload.
