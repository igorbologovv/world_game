# Colibri Plant DNA Viewer V1

This is a second binary in the existing standalone surfel-cache Cargo package, sharing its lockfile and HUD. The original executable remains the default. It does not yet write Fauna cache pages or modify the planetary renderer.

Run from repository root:

```sh
python tools/plant_dna_compile.py --all
CARGO_TARGET_DIR=target/colibri-surfel-cache cargo test --release --locked --manifest-path experiments/colibri-surfel-cache/Cargo.toml --bin plant-viewer
CARGO_TARGET_DIR=target/colibri-surfel-cache cargo build --release --locked --manifest-path experiments/colibri-surfel-cache/Cargo.toml --bin plant-viewer
./target/colibri-surfel-cache/release/plant-viewer --plant sword_fern --width 1920 --height 1080
```

Left/right arrows select species, drag orbits, scroll zooms, 1 shaded, 2 point view, 3 normals, + / - adjust density, R resets camera, H hides the HUD.

The loader flattens adjacent control sections into 256-byte GPU span records. The vertex shader reconstructs each surfel position, finite-difference normal and interpolated linear RGB directly from its span and sample coordinates. Only the integer sample schedule is camera-dependent; no CPU point array, intermediate triangle mesh, or expanded GPU point buffer is created. The screen-facing raster quads are only surfel footprints. A 1.5M sample limit bounds work per frame. Current allocation reserves a 100,000-span storage buffer (24.4 MiB), independent of point count. HUD upload size reports active span bytes, not total allocation. The optional GPU timer includes ground, plants and HUD; when supported the runner waits for query readback, so FPS is serial and not a production throughput measurement.

Supported: round tubes, four-sided spindles, caps, open and closed blades, section colors. Interpolation matches the offline V1 control surface (piecewise linear), not the smoother native DNA spline evaluator. Ordinary tube colors are section averages; no texture UV fit. Current sampling uses conservative projected length estimates and circular screen footprints; expect edge overdraw and possible gaps at grazing angles. It is an initial geometry inspector, not a fidelity proof. Original GLB split view, growth editing, cache page writes and world integration are follow-up steps. Shader and loader tests are provided; validate on the target machine before relying on output.
