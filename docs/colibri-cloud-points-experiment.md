# Experiment: fair cumulus as points instead of a ray march

Status: proposed. Owner of the decisions: the project owner. This is a
time-boxed experiment, not a stage of `colibri-sky-plan.md`. Its only job is
to answer one question with captures and numbers:

> Can the fair-weather cumulus field look better than the ray-marched version
> at equal or lower GPU cost, if clouds are drawn as points with an
> order-independent accumulation, in the spirit of the Igor point renderer?

## Why

Three review rounds on the ray-marched field (`cloud_fair_cumulus.wesl`) showed
the limit of that approach on the owner's machine:

- Far clouds from the 25 m LES shapes look right; near clouds look smooth and
  plastic, and surface detail from noise barely shows.
- Cost grows with pixels × steps. At the real 1920×1008 window the in-game
  cloud cost reached 6–8 ms, against a budget of about 1.5–2.5 ms.

Points move the cost from "pixels × steps" to "number of points", and near
detail becomes "more, smaller points" instead of noise on a coarse grid. This
is how the Igor renderer already handles vegetation.

## The core idea

Clouds are translucent. The opaque point path keeps only the nearest point per
pixel (`atomicMin`), which cannot composite translucent layers. This
experiment uses two passes, both order-independent:

1. **Front pass (`atomicMin`).** Every cloud point writes its depth. The result
   is the depth of the front cloud surface per pixel, `z_front`.
2. **Accumulation pass (`atomicAdd`, fixed point in `u32`).** Every point adds,
   to its pixel:
   - its optical depth `τ_i` → the sum gives the exact transmittance
     `T = exp(-Σ τ_i)`, which does not depend on order;
   - a front-weighted colour `w_i · a_i · C_i` and weight `w_i · a_i`, with
     `a_i = 1 - exp(-τ_i)` and `w_i = exp(-k · (z_i - z_front))`. Points deep
     behind the front surface lose their weight quickly, which approximates
     front-to-back compositing for dense clouds (a variant of weighted blended
     order-independent transparency, McGuire and Bavoil 2013).
3. **Resolve pass.** Per pixel: colour = `Σ(w a C) / Σ(w a)`, opacity
   = `1 - T`. Then the existing aerial perspective and depth-aware composite.

WGSL has no float atomics, so all sums are fixed point. Choose scales so that
the densest pixels neither overflow nor lose the faint fringe, and test both.

## Points

- **Source:** the existing LES shape library (`assets/clouds/`), placement and
  shared base from `fair_cumulus/placement.rs`. Nothing in the weather or
  placement changes.
- **Interior:** one point per occupied 25 m voxel (or fewer for distant
  instances), carrying optical depth for its footprint.
- **Surface:** densify points on the cloud surface, using a signed distance
  field to place them, so outlines and bulges are made of small points.
  Cauliflower detail is jitter of those surface points at several scales, not
  noise evaluated per ray step.
- **LOD:** point count per instance by projected size, as the forest does.
  Splat footprint grows with distance only as much as needed to avoid holes
  (1–3 px).
- **Flat base:** no surface points below the shared condensation level.

## Lighting

Reuse what exists. Each point takes its sun and sky optical depths from the
current light table (`cloud_fair_light.wesl`) and is shaded with the same
`shade_cumulus` model, so any visual difference comes from the points, not
from a different lighting model. Do not add new lighting in this experiment.

## Scope and steps

Branch `experiment/sky-cloud-points`, based on `experiment/sky-2-cumulus-field`.
Behind `IGOR_SKY_CUMULUS_POINTS=1`; the ray-marched field stays the default.
Own module in `crates/world-terrain/src/clouds/` and own shaders; do not modify
`vendor/igor-renderer` (it is being moved to its own repository, see
`docs/renderer-split-plan.md` on `plan/renderer-split`).

1. **One cloud.** Render a single large library shape as points at the
   `up-45` and `spawn-mid` poses. Compare side by side with the ray march.
   Stop and report if the accumulation does not look like a solid cloud.
2. **The field.** All instances within the current instance radius; the far
   horizon band stays as it is.
3. **Detail and LOD.** Surface densification and multi-scale jitter; point
   budget by projected size.
4. **Measure** at 1024×576 captures and in game at 1920×1008.

## Success criteria

The experiment succeeds if, from the same poses and seed:

- near clouds show crisp outlines and visible surface relief, judged by the
  owner on side-by-side captures against the ray march and against the
  reference photos in `target/sky-references/` if present;
- the in-game cloud cost at 1920×1008 is at most the ray-marched field's, and
  ideally within 2.5 ms;
- a still camera shows no flicker, and a slow rotation shows no more shimmer
  than the ray march (same temporal-variance measurement as Stage 2).

If it fails, record why in this file: that is a useful result too.

## Known risks

- **Atomic contention:** hundreds of points may hit one pixel in dense clouds.
  Measure, and consider tile-local accumulation in workgroup memory.
- **Fixed-point range** for optical depth and colour sums.
- **Approximation error** of the weighted colour for thin, layered clouds.
- **Camera inside a cloud:** points at the near plane become huge. Out of scope
  for this experiment; clamp or skip.
