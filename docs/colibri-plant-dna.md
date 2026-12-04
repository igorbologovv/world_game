# Colibri Plant DNA integration

This branch combines Fauna (bounded GPU surfel cache) and Parametric Trees (native tube DNA) while retaining both benchmark implementations. The six overlapping renderer files and their dependent changes are deliberately isolated rather than blindly merged. The planetary application continues using `vendor/igor-renderer`; the DNA benchmark uses its original renderer snapshot in `experiments/colibri-dna/vendor/igor-renderer`. Neither source branch is modified.

## Run the retained implementations

```sh
CARGO_TARGET_DIR=target/colibri-surfel-cache cargo run --release --locked --manifest-path experiments/colibri-surfel-cache/Cargo.toml -- --mode cached --terrain 20 --coverage 98 --cache-mib 256 --eye-height 0.34
IGOR_DNA_NATIVE=1 IGOR_DNA_PIXEL_STEP=0.8 CARGO_TARGET_DIR=target/colibri-dna cargo run --release --locked --manifest-path experiments/colibri-dna/Cargo.toml
```

## Shared plant pipeline (implementation pending)

- Extract the pure tube center/radius/frame and derivative evaluation from the native DNA evaluator; keep fork handling optional and bounded.
- Define a blade as an axis and transported frame with independent left/right widths, camber and twist; deterministic spatial masks give serrations and holes. Use a compact profile representation capable of circular, oval, narrow and lobed shapes.
- Generate deterministic parent-child graphs from seed and per-generation branch count, angles, length/radius reduction, leaf attachment rules and materials. Bound recursion and descriptor count.
- Compile both primitives to surface descriptors, not triangle meshes. Allocate nested deterministic sampling prefixes by projected area, including coverage-preserving coarse tiers. Integrate with the existing Fauna patch cache, prediction, fences and bounded allocations. Keep the existing renderer available as a reference.
- Provide an interactive single-plant lab with shape and branching controls before populating terrain. Validate stationary/revisit cache hits and motion, visual coverage, memory and timings; do not compare unmatched scenes as performance results.

The merge itself does not implement these pending features or establish that both executables compile after relocation. Local Rust/WGSL tests and Vulkan verification are required.
