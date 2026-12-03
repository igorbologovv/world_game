# Colibri procedural butterflies (first fauna prototype)

Enable with `IGOR_BUTTERFLIES=1` and `IGOR_PLANT_POINTS=1`.

Six shared wing/body color variants, 24 local individuals, analytic flight paths and wing flapping using independent rigid transforms. The 122,880 point records (1.875 MiB of raw point payload) are generated once, then use the existing paged point renderer and projected-density selection. No source mesh or extra render pass. Geometry upload is managed by the existing cache. CPU only updates instance transforms and samples terrain; the GPU applies transforms and lights the points.

This is a visual prototype, not a population/ecology simulator. There is no flower targeting, landing, collision with trees, or species-accurate wing shape yet. Local sites are regenerated after moving 26 m from their center; water and cleared terrain are excluded from initial placement. Butterflies fade from 39 to 55 m and are hidden above 34 m over local terrain. The six colors are stylized rather than taxonomically exact.

Use a ground-level camera to inspect them. Disable with `IGOR_BUTTERFLIES=0`.

See [Colibri bees and dragonflies](colibri-insects.md) for the other insect flags and inspection mode.
