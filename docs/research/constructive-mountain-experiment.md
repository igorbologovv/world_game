# Constructive mountain morphology experiment

Opt-in `--terrain-deformation constructive` (namespace v22) or `constructive-ground` (v23, with the v21 ground-scale detail), with `--hydrology off`. `structural` (v18) and `structural-ground` (v21) remain unchanged reference modes; multiscale (v17) stays the default.

## Architecture

The mountain system is split into a persistent structural skeleton and a separate surface evaluator. This follows the generation/field split of the Cloud Tree (`Hierarchy::generate` vs `CloudField`).

- **Network** (`igor-renderer: planet_generation/mountains/network.rs`, `MountainNetwork`). It is built once per world when the mode is first selected (about 4 s for seed 42, in parallel and deterministic), then shared by all clones. It is independent of the camera and the footprint. It stores only centerlines, longitudinal crest controls, lithology descriptors and a spatial index:
  1. **Backbone.** All 709 ridges of the existing `RidgeTree`, with their attachments. Their long-wave crest shape follows the descriptor's relative crest heights, and child ridges start at their parent's crest height.
  2. **Massif axes.** Relief allocated far from any backbone corridor gets a root crest along the existing regional orientation field (`RidgeDirection`), falling back to the geological strike. A root extends until the allowance falls below 45 % of its seed value. This was needed because about 62 % of the area with more than 300 m relief budget lies over 25 km from any tree ridge.
  3. **Subsidiary ridges, spurs and foothills**, grown level by level. Each child:
     - starts exactly on its parent's crest at the parent's height;
     - departs at 36–102° from the parent and is bent toward the local strike in proportion to rock anisotropy;
     - inherits the parent's lithology and the relief allowance at the attachment;
     - descends along a crest whose shape follows the rock: resistant, cohesive rock gives convex shoulder-holding crests, weak rock gives concave crests.

     Its length is the start relief divided by a level-dependent mean descent: 1.2–3.2° for ranges leaving a root, up to 8–15° for deep spurs. It ends where the allowance fades or the land ends. Side changes, gaps (0.6–1.7 parent half-widths), angles, bends and lengths are all seeded and irregular. Subdivision ends at physical scales: crest relief under about 120 m, half-width under 420 m, or length under 2 km or 1.8 half-widths. There is a hard safety cap at 7 levels; in practice the hierarchy reaches 4.
  - **Width.** A half-width is the crest relief divided by the rock's mean flank slope. That slope uses the ridge tree's flank ranges, scaled by level (0.36, 0.58, 0.80, 0.94, 1.0). Upper levels therefore act as broad massif supports, and steeper ridges and spurs sit on their flanks.
  - **Foothills** broaden as they descend: flanks become up to 45 % gentler.
  - **Clearance.** Corridor occupancy (overlap above 0.62 × the summed half-widths) shortens or rejects proposals. Overlap is allowed only at the parent junction. This prevents excessive ridge density and leaves valleys between spurs.
  - **Peaks and saddles.** Each crest has irregular peak/saddle controls with jittered wavelength (about 1.05 half-widths) and gaps (0.30–0.85 wavelength). Alternation is probabilistic. Prominence grows with rock strength. Controls are interpolated by monotone cubic Hermite, so they are C¹, exact at extrema and never overshoot. No control of a child exceeds its junction height.
  - **Determinism.** Node identities and random streams derive from parent identity and proposal order, as in the Cloud Tree.
  - **Index.** Crests are indexed in five support classes with the existing ridge chord BVH (`ChordIndex`, now constructible from arbitrary segments), so small spurs never widen the search for large ranges.
- **Surface** (`mountains/surface.rs`). The `MountainSurface` trait has one implementation, `ProfileSurface`, which reuses the existing `profile.rs` cross profile and its moment-preserving footprint filter. Profile parameters vary continuously with the descriptors, so no rock family maps to a rigid shape:
  - **sharp:** resistance and fracture give low α, concave β and small crest rounding;
  - **table / escarpment:** flat-lying cohesive layers give high α (flat top, steep shoulder);
  - **massive:** cohesive unlayered rock gives broad rounded massifs;
  - **weathered:** weak rock gives convex crests with long footslopes;
  - **cuesta:** layering, anisotropy, strike alignment and moderate dip give asymmetric scarp and dip-slope sides;
  - **benches:** in layered rock, a monotone reparametrization of crest distance adds structural benches on the flanks. They fade as the footprint coarsens.

  Crest rounding is at least 2 % of the half-width, so the crest stays C¹ with no mesh-scale cusp. Crests combine by a bounded smooth union: exact maximum on crests and feet, so overlaps never accumulate elevation. Near its junction a child is suppressed on and behind the parent crest, using the same subordination rule as the ridge-profile mode, so it emerges from the parent's flank without a knob or notch. Unresolved crests and whole index classes retire smoothly when σ reaches 2.5–5 half-widths.
- **Composition** (`multiscale/constructive.rs`). `relief = hills + regional datum + R·resolved·(1.15·(M − 0.28) + secondary)`:
  - The hill budget, the regional datum and the allowance `R` are those of structural. `M ∈ [0, 1]` is the network landform, and 0.28 is its measured mean over mountain land.
  - The terrain stays within `±0.885 R` of the datum, inside the structural ±R budget.
  - Where `R = 0`, and at continental footprints, the result is bit-identical to structural (tested).

## Replaced mechanisms

The structural 58 km (46 %) and 9 km (40 %) ridge noise fields, and the saturating `profile/(profile+R)` crest term, are replaced by the network landform. The 2.8 km crag field (C² rounded, v21) and the 1.05 km ravine field remain as secondary deformation, at 6 % and 2 % of `R` instead of 11 % and 3 %. They are masked to 30 % on valley floors. Regional placement, relief allocation, uplift, coastlines, the hill budget, the ground-scale detail, the planetary LOD and the existing `Mountains` profile model are untouched.

## Next step: Mountain Tree (oriented, deformable ellipsoids)

The network already carries what an ellipsoid representation needs. A `MountainTreeSurface` can implement `MountainSurface` from the same `MountainNetwork` without regenerating it:

- Place an oriented superellipsoid per crest control span. Use the crest tangent as the major axis and the half-width and asymmetry for the transverse semi-axes, with skew toward the scarp side. Set the vertical semi-axis from the crest height, and the squareness exponent from the profile family: blocky for tables, pointed for sharp ridges.
- Evaluate only the upper envelope of each support as a radial height, so the result stays a height field compatible with the existing LOD and filters.
- Children are already attached to their parent's crest and inherit orientation, height and allowance. The Cloud Tree rule (child centre on the parent's deformed surface) holds by construction.
- Unlike clouds, combine by the same bounded union (not a density sum), keep the junction subordination, and clip supports at the lithology boundaries stored on each crest. This avoids overlapping rounded blobs and keeps valleys and discontinuities.
- Reusable Cloud Tree principles: path-derived random streams, compact C¹ kernels such as `(1 − s²/2)²`, subtree bounds for culling, and the generation/field split. The cloud implementation is not modified.

## Limitations

- Within mountain belts, about 30 % of high-relief land still lies between crest supports (seed 42). There the surface is the valley datum plus the hill budget, so some valleys and basins are broad and flat rather than V-shaped.
- Spurs on massif axes often read as short lens-shaped ridges. Depth-3 spurs are rare, because the 2 km and 420 m termination scales sit close to their sizes.
- Massif axes follow the orientation field closely and can look parallel and comb-like in fold belts.
- Descriptors are sampled at crest ends and blended linearly. Contacts crossed mid-crest are smoothed, and individual rock bodies are not resolved.
- The mean landform drops by about 0.07 at 20 km footprints, before retiring to the datum at 30–61 km. That shifts mean height at continental LOD by about 0.08 R.
- No river incision or erosion. Hydrology must be off: hydrology on is rejected.
- No numerical roughness tuning or systematic visual study was done; parameters were set from structural reasoning and a few hillshade checks.

## Launch (same seed and observer)

```sh
# Reference
cargo run --release --locked -p world-client -- --planet geography --seed 42 --hydrology off --terrain-deformation structural-ground --view ground --eye-height-m 1.8 --latitude-deg 44.759469 --longitude-deg 140.132351
# Constructive
cargo run --release --locked -p world-client -- --planet geography --seed 42 --hydrology off --terrain-deformation constructive-ground --view ground --eye-height-m 1.8 --latitude-deg 44.759469 --longitude-deg 140.132351
```

Replace `--view ground --eye-height-m 1.8` with `--view aerial` for an overview of the same coordinates.
