# Analytic cloud field experiment

This branch uses the existing planetary population, weather, wind, archetypes,
prototype seeds and instance placement. Enable the experimental renderer with
`IGOR_CLOUD_TREE=1 IGOR_CLOUD_ANALYTIC=1` (keep the usual launch arguments).
Without the second variable the existing renderer remains the baseline.

All visible instances use analytic compact polynomial ellipsoid integrals,
with host-depth clipping and camera-inside support. Bricks, surface extraction,
shell splats and lighting atlas generation are bypassed. The existing far
weather field is retained as a background fallback, not yet analytic.
The first version uses symmetric sheared kernels, provisional per-node
self-shadowing, approximate depth order and screen-space tile lists.
No inter-node or inter-cloud shadow transport yet; no mass-conserving LOD
aggregation or procedural child reconstruction yet. It is not expected to
match the original morphology or lighting.

Validate compilation and WGSL on the target machine before benchmarking.
Compare identical weather seeds and camera paths, including dense overcast,
ground, flight, orbit and inside-cloud views. Record GPU total and composite
time, CPU prepare time, node count and memory. No performance claim is made.

## Morphology iteration

Asymmetric radii, seeded angular deformation, soft base, coherent erosion and dissolution are approximated with three fixed weighted density samples correcting the analytic envelope integral. Unresolved detail fades with projected size. Shared lighting uses a representative optical depth and sun integrals over view-ray candidates, not a full sun-space index. Off-ray shadows, exact original density, and performance remain unverified.

## Rounded core / soft fringe iteration

The analytic branch now retains smooth compact ellipsoid supports, shifts their centers mildly to retain asymmetry, and only carves density inward. Detail fades according to the projected shortest axis. Dedicated wisp nodes have capped aspect ratio and reduced extinction. Large resolved billows use five fixed quadrature points, smaller ones three. The approximate sun column uses the rounded envelope to avoid noisy one-sample shadows. These are provisional morphology choices, not the exact original combined density field; visual quality and GPU cost need testing.
