# Colibri Clouds V1 (experimental)

Select using F6 (volumetric → Colibri → legacy → clear) or start with COLIBRI_CLOUDS=1. The default remains the reference volumetric renderer.

GPU compute evaluates stable cubemap groups with distance-dependent subdivided cells, spherical wind advection at 8 and 22 m/s, weather/noise fields and per-point scattering. A point is a compact quartic ellipsoid, not a billboard. Screen tiles contain bounded point indices. The half-resolution resolve analytically integrates each ellipsoid over the visible ray interval, splits optical depth into 12 bins and composites front to back. Existing temporal resolve and HDR depth-aware upsample are reused. The point and tile buffers persist per view; visible records and lighting are regenerated on the GPU each frame. Overfull tiles or point buffer exhaustion use the reference march to avoid random holes. The cloud shadow on terrain and independent weather evolution are not implemented yet; validate visual quality, capacity pressure, transitions and GPU time before enabling by default.

Validation: cargo check -p world-client; cargo test -p world-client cloud_altitude_sweep -- --ignored --nocapture. Use matching poses and compare render/colibri_cloud_prepare and render/colibri_cloud_resolve GPU time against render/cloud_ray_march. GPU execution not verified by the authoring session.

## V1.1 optical cache

Two GPU tables (262144 records each, total 10 MiB) retain view-independent density, height and solar optical depth between successive frames. Screen projection and phase-dependent scattering remain live. A unique logical point ID identifies stable samples, and a collision only causes a recompute. Cache invalidation follows sun direction and elapsed simulation time (0.75 s maximum). The current table is cleared and rebuilt from visible samples; previous records are read only. Parent-level planet occlusion rejects hidden groups before subdivision. This preserves existing LOD, tile capacities and fallback. Cold-cache/epoch changes may still produce spikes; this is not a permanent global cloud cache. GPU validation pending.
