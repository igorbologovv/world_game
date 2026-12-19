# Regional erosion experiment

Use the same seed-42 20 km square and 10 m grid as the
[regional surface-water experiment](regional-surface-water-experiment.md).
Launch from the workspace root with a common viewpoint:

```sh
view=(--planet geography --seed 42 --terrain-deformation legacy \
  --view ground --eye-height-m 28000 --tilt-deg -90 \
  --latitude-deg 44.759469 --longitude-deg 140.132351)

cargo run --release --locked -p world-client -- "${view[@]}" --hydrology off
cargo run --release --locked -p world-client -- "${view[@]}" \
  --erosion-iterations 4 --erosion-time-scale 40 --hydrology off
cargo run --release --locked -p world-client -- "${view[@]}" \
  --erosion-iterations 4 --erosion-time-scale 40 --hydrology regional-water
```

The original regional-water experiment remains available with
`--hydrology regional-water` and no erosion iterations. Set the iteration
count and dimensionless erosion time multiplier to inspect other stages.
Each configuration has its own cache in `.igor-cache/regional-erosion/`.

Each iteration solves four hours of 12 mm/h rainfall followed by two hours
without rain. Rock permeability controls infiltration, and evaporation also
removes water in the dry interval. Integrated directional water flux and
downslope gradient determine sediment transport capacity. Existing rock
resistance controls bedrock entrainment. Deposited material is entrained
first, and sediment follows the hydraulic links, depositing where capacity
falls. Each event bounds incision and deposition at 2 m and redistributes
newly oversteepened slopes with a bounded 0.5 m gravity transfer. Material
remaining mobile due to these bounds is retained for subsequent events.
The time multiplier accelerates material evolution independently of
hydraulic time. No river paths or drainage outlets are imposed.

The final diagnostic uses six hours of 2 mm/h rainfall and two dry hours.
Retained pools and wet cells carrying at least 0.003 m³/s during the mild
event define the displayed persistent drainage. Transient water depth
and dry-end storage remain in the cache. The rendering uses the same
regional water mesh and its 3 cm display threshold. Terrain displacement
is interpolated from the separately cached solid-volume fields, with
footprint-filtered levels and a fixed outer ring.

The four-iteration, scale-40 run conserved 81.6 million m³ of rainfall
(including 8.203 million m³ exported and 4.172 million m³ infiltrated or
evaporated) to a residual of 0.000026 m³. Of 192.705 million m³ of eroded
solid volume, 144.577 million m³ was deposited, 47.107 million m³ remains
mobile, and 1.022 million m³ left the domain. The solid-volume residual is
below 0.000001 m³. The net displacement ranges from −8 to +8 m.
