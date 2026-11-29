# Planetary world

Bevy 0.20 client and offline generator for a planet with a 3,389.5 km reference radius.
The runtime adds meter-scale terrain relief to the continental heightmaps and
reprojects the shipped 100 km river and lake meshes to the current radius.

```sh
cargo run --locked -p world-client
cargo test --workspace
```

The default launch opens the main menu. Choose **New Game**, rotate the planet
with right-drag, scroll to zoom, click dry land, then choose **Confirm** (or
press Enter) to start in first person at the selected location. Escape returns
to the menu during selection. The location is session-only; settlement territory
and economy relocation are not part of WG-6.

For direct developer exploration, use `cargo run --locked -p world-client -- --spawn palm-coast`.
This starts in first person at Palm Coast, facing a sunlit coconut palm grove. The **Coconut palm** label points to the closest palm at the spawn.
Press **V** to open the map. To start at the original river region, run `cargo run --locked -p world-client -- --spawn starter-river`.

Scroll out in the map view and right-drag to rotate the globe. Hold **Ctrl**
and **left-click** a visible location to teleport the explorer there. The map
zooms in at the destination. Dry ground lands the explorer, and ocean or river
targets put the explorer in flight above the surface. A plain click starts
normal travel.

Use `cargo run` to launch Linux development builds with their shared Bevy
library. Give each worktree its own `CARGO_TARGET_DIR` if you set it manually.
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
