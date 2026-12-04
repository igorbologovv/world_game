# Analytic background cover
In DNA mode, the existing ground ecology still chooses sites and kinds from the same
deterministic RNG stream and terrain tests. A library-owned catalogue shares 34
small analytic recipes: three variants at three moisture levels for grass, reeds
and gravel, three fern variants and four flower colours. Blade surfaces are
piecewise ruled sections; pebble profiles use Tube spans. Each recipe has an
area-weighted progressive prefix capped at 65,536 points. Near sites reference
shared Arc geometry, with no CPU triangle generation or expanded point bake.
Existing GPU reconstruction, coefficient residency, point-page cache and
off-screen prefetch are reused. The old background path stays available in
explicit --baseline mode. The horizon path packs tiny CPU-evaluated previews of
the same analytic recipes into its existing clusters; it is not GPU-only yet.
Flower crown positions use the same local transform as their rendered template.
The exact per-site random shape and wind direction differ from the legacy
batched mesh, but the root layout and RNG consumption are preserved. No density
increase or new moss/litter layer in this step. Separate woodland fern and fauna
are unchanged. No ocean, clouds, terrain, tree or stable branch edits.

Validation on the target machine: ./run.sh and ./run.sh --baseline at the same
saved position, then compare render/igor_plant_prepare, render/igor_plant_material,
DNA generation, cache occupancy, deferred instances and visual coverage during
movement. Unit tests cover finite bounded recipe samples, rank monotonicity,
shared catalogue geometry and CPU preview generation. GPU runtime testing pending.
