# Ground-scale terrain experiment

Opt-in `--terrain-deformation structural-ground --hydrology off`. Structural v18 and multiscale v17 remain references. The revised experimental namespace is v21 (v19 and v20 remain available in Git history).

A separate signed local displacement uses 175 m, 70 m, 31 m, 8.5 m and 4.5 m correlation scales, conservatively bounded by 13.3 m before shoreline protection. Following visual feedback on v19, kilometre-scale character fields (2400 and 850 m) and a 230 m exposure field now independently control broad hills and fine rock roughness. Regional resistance, cohesion and relief shift their activation; layering controls ledge shape. Quiet patches retain gentle undulations and centimetre-scale fine amplitudes, while rocky patches have stronger short-scale variation. Each band has independent amplitude allocation and quiet ground favors the broader 70 m band over exposed rock detail. Regional lithology averages are smoothly blended across province contacts; the experiment does not yet model individual rock bodies or sediment transport. It is not a geological erosion model. Marine beds and closed dry basins are excluded; shore protection fades the residual near the coast. At footprints of 113.75 m or larger the local term is exactly zero.

The experimental LOD allows level 19 (nominal 0.6465 m spacing); the existing leaf budget, stitching and async jobs remain. Experimental fine normals use a 0.2 m minimum derivative step. Ground spawn uses a 0.65 m footprint. Hydrology is explicitly disabled for this experimental launch.

```sh
cargo run --release --locked -p world-client -- --planet geography --seed 42 --hydrology off --terrain-deformation structural-ground --view ground --eye-height-m 1.8 --latitude-deg 41.411966 --longitude-deg 138.059422
```

Compare with `structural` at the same coordinates. Mountain-region candidate: 44.759469, 140.132351.

This change was prepared through the GitHub API. Rust compilation, numerical benchmarks, collision/LOD seam checks and visual inspection have not been performed. Added unit assertions are not claimed to have passed.

The v20 parameter choices are experimental, based on the user's visual feedback. New assertions cover quiet and exposed end members, the material response, and the conservative bound. Compilation, sampling distributions and visual assessment of v20 remain pending.

## v21: crest sampling correction

Visual feedback shows serrated mountain crests. Source inspection identified a real derivative discontinuity in the structural ridge and crag functions `(1 - abs(n))^p`, which can cause grid-dependent serration; the screenshot alone does not establish that it is the only cause. In structural-ground only, replace the cusp by a C1 quadratic approximation to absolute value, matching the original flanks outside a footprint-dependent radius. Fade unresolved shaped bands toward their reference means earlier, and use half the footprint for the normal derivative step (minimum 0.2 m). Keep the previous ground-scale amplitudes, fitted ridge profiles, regional allocations, leaf budget, stitching and reference modes. The old v20 is retained in history. Added crest derivative and coarse-limit regression tests; compilation and visual validation are pending.
