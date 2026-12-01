# Colibri Clouds V1 (experimental)

Select using F6 (volumetric → Colibri → legacy → clear) or start with COLIBRI_CLOUDS=1. The default remains the reference volumetric renderer.

GPU compute evaluates stable cubemap groups with distance-dependent subdivided cells, spherical wind advection at 8 and 22 m/s, weather/noise fields and per-point scattering. A point is a compact quartic ellipsoid, not a billboard. Screen tiles contain bounded point indices. The half-resolution resolve analytically integrates each ellipsoid over the visible ray interval, splits optical depth into 12 bins and composites front to back. Existing temporal resolve and HDR depth-aware upsample are reused. The point and tile buffers persist per view; visible records and lighting are regenerated on the GPU each frame. Overfull tiles or point buffer exhaustion use the reference march to avoid random holes. The cloud shadow on terrain and independent weather evolution are not implemented yet; validate visual quality, capacity pressure, transitions and GPU time before enabling by default.

Validation: cargo check -p world-client; cargo test -p world-client cloud_altitude_sweep -- --ignored --nocapture. Use matching poses and compare render/colibri_cloud_prepare and render/colibri_cloud_resolve GPU time against render/cloud_ray_march. GPU execution not verified by the authoring session.
