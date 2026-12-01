# Low-sun shadow experiment

Use original volumetric clouds (omit COLIBRI_CLOUDS=1). Shadow maps already persist. Frame job/uniform buffers keep high-water capacity and only grow independently; same-size screen resources are reused. Bind groups are rebuilt when buffers grow. First allocation and later capacity growth still occur.

Low sun (sun.y below 0.25): coarser shadow-only LOD, more for far casters, fade shadow strength from sun.y 0.03 to 0.10. Camera point sampling is unchanged. Twilight shadow detail can change. Cache reuse now precedes candidate/job planning; default two frames at low sun, with the original strict pose, scene, sun and 0.10-second validity checks. Cache hits omit shadow-only candidates and shadow dispatches. Animated shadow motion can lag slightly. Separate per-cascade or static/dynamic caching is not implemented.

A/B: IGOR_SHADOW_ADAPTIVE=0 IGOR_FOREST_SHADOW_CACHE=0 restores previous shadow detail and no reuse (allocation fix stays). IGOR_SHADOWS=0 disables point-forest shadows. IGOR_SHADOW_STATS=1 prints per-frame sun, sample/block/batch counts, reuse, planning time and capacity growth; logging may perturb performance. Use F2 and clouds OFF to isolate shadows. Build and GPU testing pending.
