# Close-range analytic plant density
The old one-pixel PointList path clamps the sample count to the offline base
recipe count even if the projected surface needs more points. Like the forest
near-density policy, analytic plants now allow up to 8x the base count,
limited by projected area, at a distance of 1 m or less from their scaled
local bounds. The cap fades linearly to 1x at 3 m. Distant clusters, legacy
clouds, fauna and the forest renderer keep their existing density rules.
Additional samples are deterministic, disjoint extensions of the existing
sequence. They are generated into independently evictable 65,536-point
ranges only when requested. Base visible requests precede refinement; each
frame's requested ranges are protected from reuse. The total point-page
pool and generation budget remain 512 MiB and 8 MiB per frame. Off-screen
base ranges may be evicted when needed for visible refinement. If capacity
or generation time is exhausted, the initialized base remains visible.
The shader separates its destination offset from the absolute sample index.
Logs show near-detail points, pending near chunks and reserved near cache MiB
(within the pool, not additional GPU allocation). No model file repack
needed. The density increase can reduce close-up FPS and cannot guarantee
complete pixel coverage at arbitrary magnification. Local compilation and
GPU image/performance validation pending. No changes to water, terrain,
clouds, trees or the stable branch.

## Extended middle-distance refinement
Visual testing showed improved close shrubs but sparse reeds and ferns farther
away. The density cap is now 16x at <=1 m, 8x at 3 m, 4x at 6 m and 1x at 12 m,
interpolated continuously. The original projected-area target is multiplied by
up to two in this range. Suffix chunks are scheduled by progressive layer
before distance so one very close model does not monopolize refinement. The
512 MiB pool and 8 MiB generation budget remain unchanged. No expansion of
legacy geometry or horizon clusters; no point-radius increase. This is a
quality/performance experiment, not yet validated on the target GPU.
