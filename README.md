# Planetary world

Bevy 0.20 client and offline generator for a planet with a 3,389.5 km reference radius.
The runtime adds meter-scale terrain relief to the continental heightmaps and
reprojects the shipped 100 km river and lake meshes to the current radius.

```sh
./run.sh
cargo test --workspace
```

The canonical planetary launch is `./run.sh`. It restores the saved explorer location (save with F9 first), prepares missing or stale Plant DNA assets and enables the current ocean, forest and vegetation profile. All launch settings live in that script. Use `./run.sh --spawn palm-coast` for the coastal demo or `./run.sh --spawn starter-river` for the river region. Press **V** to open the map. Use `./run.sh --rebuild-dna --prepare-only` to refresh DNA without starting the client.

Scroll out in the map view and right-drag to rotate the globe. Hold **Ctrl**
and **left-click** a visible location to teleport the explorer there. The map
zooms in at the destination. Dry ground lands the explorer, and ocean or river
targets put the explorer in flight above the surface. A plain click starts
normal travel.

[Colibri Atmospheric Field V1](docs/colibri-atmospheric-field.md) drives
planetary clouds. F6 cycles the cloud render modes. The launch settings
include the previous procedural source for comparison.

The launcher uses `cargo run` internally to resolve the shared Bevy library
and uses this checkout's own `target` directory. Logs are written to
`/tmp/colibri-plant-dna.log`.
The client uses assets packaged beside the executable or assets from the
checkout that built it. Set `BEVY_ASSET_ROOT` to override the asset source.

Keep `bevy_terrain` beside this checkout. Run
`cargo run --locked -p world-generator` to regenerate assets in the current
working directory. For an isolated bake, see the
[running and testing instructions](docs/ARCHITECTURE.md#running-and-testing).

## Forest canopy coverage experiment

The canopy atlas now uses the same coarse occupancy transfer as the global
cubemap (average crown area, then convert to covered fraction). This is an
isolated data-generation change intended to reduce coverage discontinuities.
The experimental terrain shader and F10/F11 diagnostics were rolled back
after an in-game terrain rendering regression. F9 now has a fourth (diagnostic-only) mode showing the actual weighted
local/globe contribution. Cascades 0..5 are blue/cyan/green/yellow/orange/red,
while magenta denotes the global cubemap. Nearby tree geometry is unchanged.
The diagnostic is composited after lighting, and the normal mode takes the
original rendering path.

[Architecture and crate ownership](docs/ARCHITECTURE.md) · [Agent development rules](AGENTS.md)
