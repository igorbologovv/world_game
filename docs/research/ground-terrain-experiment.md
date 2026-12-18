# Ground-scale terrain experiment

Opt-in `--terrain-deformation structural-ground --hydrology off`. Structural v18 and multiscale v17 remain references. The experimental namespace is v19.

A separate signed local displacement uses legacy-inspired 175 m, 31 m, 8.5 m and new 4.5 m correlation scales, bounded by 17.42 m before shoreline protection. Persistent patches vary exposure, rounded forms and ledge-shaped residuals. Regional lithology averages are smoothly blended across province contacts; the experiment does not yet model individual rock bodies or sediment transport. It is not a geological erosion model. Marine beds and closed dry basins are excluded; shore protection fades the residual near the coast. At footprints of 113.75 m or larger the local term is exactly zero.

The experimental LOD allows level 19 (nominal 0.6465 m spacing); the existing leaf budget, stitching and async jobs remain. Experimental fine normals use a 0.2 m minimum derivative step. Ground spawn uses a 0.65 m footprint. Hydrology is explicitly disabled for this experimental launch.

```sh
cargo run --release --locked -p world-client -- --planet geography --seed 42 --hydrology off --terrain-deformation structural-ground --view ground --eye-height-m 1.8 --latitude-deg 41.411966 --longitude-deg 138.059422
```

Compare with `structural` at the same coordinates. Mountain-region candidate: 44.759469, 140.132351.

This change was prepared through the GitHub API. Rust compilation, numerical benchmarks, collision/LOD seam checks and visual inspection have not been performed. Added unit assertions are not claimed to have passed.
