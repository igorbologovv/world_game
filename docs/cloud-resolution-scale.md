# Cloud layer resolution scale

`CloudSettings::layer_scale` sets the resolution of the whole Cloud Tree layer (recipe surface core, translucent shells and surface band, near-field volume) relative to the host viewport. The layer is rendered at `ceil(host × scale)` pixels and reconstructed at the host size by the existing depth-aware upscale composite.

Set the scale through `IGOR_CLOUD_SET`, in the game or the capture tests:

| Override | Layer |
| --- | --- |
| `resolution=half` | 50%, the game default. Identical to the previous half-resolution path. |
| `resolution=80%` or `resolution=0.8` | 80%. Any value from 25% to 100% is accepted. |
| `resolution=100%` or `resolution=1` | Every cloud layer pass at the host resolution. |
| `resolution=full` | The original mode: core at the host resolution, translucent passes at half. |

The scale changes only how many pixels the cloud passes render:
- **Geometry and LOD.** Brick selection, surface levels and instance budgets use the host viewport, so draw and point counts are the same at every scale.
- **Lighting.** Lighting and the cloud distribution are untouched.
- **Far field.** The far field keeps its own march scale (`far_scale`, adaptive by default). It still stops at the cloud cores, now read at the layer's size.

Shaders select the scaled-layer path through an explicit `SHELL_LAYER` mode bit. They no longer infer it from the layer size differing from the host size, which is what allows a 100% layer.

## Comparison

These figures come from frozen scenes (`IGOR_CLOUD_TIME_SCALE=0`) at 1600×900, with the far field pinned to `far_scale=3`. The GPU is an AMD Radeon RX 6700-class (Navi 22) on Vulkan. Daytime uses `CLOUD_SUN_SECONDS=0` and sunset uses `19000`. GPU span is the cloud renderer's 30-frame median, far pass included. Repeated runs vary by about 0.5–1 ms.

| View | Day 50% | Day 80% | Day 100% | Sunset 50% | Sunset 80% | Sunset 100% |
| --- | --- | --- | --- | --- | --- | --- |
| 01 ground | 8.09 ms | 9.76 ms | 11.51 ms | 8.81 ms | 10.10 ms | 10.38 ms |
| 02 ground horizon | 8.18 | 8.71 | 10.39 | 8.26 | 9.23 | 9.44 |
| 03 ocean | 8.39 | 10.50 | 12.00 | 8.64 | 10.91 | 10.98 |
| 04 ocean backlit | 2.78 | 3.40 | 2.94 | 6.41 | 7.88 | 7.89 |
| 05 among clouds | 8.70 | 11.18 | 11.95 | 8.44 | 11.56 | 12.17 |
| 06 above clouds | 8.06 | 9.45 | 9.64 | 8.37 | 10.05 | 10.19 |
| 07 high altitude | 6.86 | 8.13 | 7.78 | 7.05 | 7.71 | 8.36 |
| 08 near space | 3.33 | 3.91 | 3.38 | 3.31 | 3.53 | 3.56 |
| 09 orbit (far field only) | 1.92 | 2.02 | 2.03 | 1.95 | 2.00 | 2.01 |
| Mean of 01–03, 05–07 | 8.05 | 9.62 | 10.54 | 8.26 | 9.93 | 10.26 |

The layer pixel count grows by 2.6× from 50% to 80% and by 4× to 100%, but the span grows only by about 20% and 30%. Per-instance work (selection, lighting caches, shadow and scattering updates) and the far pass (0.7–1.9 ms) do not depend on the layer resolution. The surface raster and the translucent accumulation account for most of the growth.

The table below gives the error against 100% in the cloud region of each frame (rows above the animated ground and water), as the mean absolute 8-bit error and PSNR:

| View | 50% | 80% |
| --- | --- | --- |
| Day 01 ground | 1.01 / 34.3 dB | 0.48 / 38.2 dB |
| Day 03 ocean | 1.42 / 32.1 dB | 0.67 / 36.2 dB |
| Day 06 above clouds | 0.52 / 37.4 dB | 0.24 / 42.0 dB |
| Sunset 01 ground | 1.59 / 31.2 dB | 0.76 / 35.1 dB |
| Sunset 03 ocean | 2.30 / 29.6 dB | 1.10 / 33.8 dB |
| Sunset 04 ocean backlit | 2.84 / 29.4 dB | 1.46 / 33.0 dB |
| Sunset 06 above clouds | 0.90 / 33.8 dB | 0.42 / 38.0 dB |

80% halves the 50% error in every view. The error sits almost entirely on silhouettes and small fragments; the shading of the cloud interiors is the same at every scale.

- **50%:** silhouettes, cloud bases and the edges of small cumulus show two-pixel stair steps. Fine billows and small holes are soft, and thin fragments merge. The effect is strongest at sunset, where bright rims and backlit edges have high contrast.
- **80%:** edges are nearly smooth, with slight stepping only under magnification. Interior detail is close to 100%.
- **100%:** the sharpest silhouettes, holes and fragments, at about 2.5 ms more than 50% in the low views.

## Reproduce

```bash
for r in 0.5 0.8 1.0; do
  for sun in 0 19000; do
    WGPU_BACKEND=vulkan IGOR_CLOUD_TIME_SCALE=0 CLOUD_SUN_SECONDS=$sun \
      CLOUD_CAPTURE_SIZE=1600x900 CLOUD_CAPTURE_DIR="target/cloud-resolution/$sun-$r" \
      IGOR_CLOUD_SET="resolution=$r,far_scale=3" cargo test --release --locked --offline \
        -p world-client cloud_tree_planetary_sweep -- --ignored --nocapture
  done
done
```

## Optical resolution: soft shading without a low-resolution layer

A 25% layer looks softer and more natural than a full-resolution one, but its silhouettes are blocky. `CloudSettings::optical_scale` (`IGOR_CLOUD_SET=optics=25%`) reproduces that shading on a 50–60% layer.

### Why 25% looks soft

The measurements below come from frozen scenes, comparing 25% and 100% and the debug outputs of the surface material (`mat_debug`).

| Hypothesis | Evidence | Verdict |
| --- | --- | --- |
| Coarser lighting mips at a smaller pixel footprint | A 25% footprint on a 100% layer changes the near clouds' interior by 0.08 (8-bit MAE). Their voxels cover several pixels at both scales. | Minor; matters only for distant clouds |
| Upsampling blur | Blurring or box-averaging the 100% image does not bring it closer to 25% (MAE 2.4–2.8 against 2.5) | No |
| Different overall tone | The mean interior luminance agrees within 1–2 levels | No |
| Lighting sampled sparsely | At 100%, sun transmittance (`mat_debug=2`) has thin bright rims along each billow, and the cavity weight (`mat_debug=9`) has many small sharp patches. A 25% layer point-samples the same field 16 times more sparsely and reconstructs it with the bilinear upscale. | Yes |

The lighting field is resolved more finely than the material it represents. Light diffuses over about a mean free path inside a cloud, but the surface material switches sharply between billows at different depths. At full resolution those switches become cut-out billow edges and hard white patches. A 25% layer band-limits the lighting by accident, at the cost of blocky geometry.

### Decoupled lighting

When the optical resolution is below the layer's, the recipe surface is lit in two steps:

1. **Light pass** (`fs_surface_light`, one fragment per light pixel). Each light pixel covers a block of layer pixels. It shades the covered layer pixel nearest the block's centre with the unchanged material and stores four values:
   - radiance;
   - view distance;
   - the block's covered share;
   - a relief proxy: wrapped Lambert of the smooth normal times half the recipe occlusion.
2. **Resolve** (`fs_surface_resolve`, per layer pixel). It keeps the pixel's own coverage and depth.
   - **Radiance.** It takes the bilinear light samples, weighted by agreement of view distance (full weight below 2% relative difference, none above 8%). Lighting blends along a billow and softly across nearby overlapping billows, but not onto distant surfaces.
   - **Fallback.** A pixel that no light sample matches, such as a small fragment in front, is shaded directly.
   - **Relief.** Fine relief returns as the ratio of the pixel's own proxy to the interpolated proxy (`optical_detail`, default 0.5, clamped to [0.6, 1.5]).
   - **Rim fade.** The fade into the density bands comes from a cubic B-spline of the light samples' covered share. It is as wide as a 25% layer's fade but continuous.

The composite rebuilds the core's outer coverage with a cubic B-spline over 4×4 layer pixels instead of bilinear taps, and keeps the radiance. Silhouettes lose the stair steps of a binary per-pixel coverage, and inside the cloud nothing changes.

The lighting footprint (atlas mips and octree shadow refinement) follows the optical resolution. Geometry, brick selection, the shells, the near volume and the far field do not change. Without `optics`, every path is identical to before; the earlier 50% capture is reproduced to within 0.0006 levels.

| Override | Effect |
| --- | --- |
| `optics=25%` | Light the surface at 25% of the host. The value must lie between 12.5% and 100%. A value at or above the layer scale only moves the lighting footprint. |
| `optics_detail=0.5` | Relief restored below the light resolution: 0 gives pure 25% shading, 1 gives full per-pixel relief. |
| `optics=layer` | Return to the layer's own resolution. |

### Results

All four configurations were frozen at 1600×900, with the far field at `far_scale=3`.

The image metrics are taken inside each cloud of the two zoom views: the ground cumulus (day) and the backlit sunset field.
- **Fine detail:** the mean absolute high-pass luminance.
- **Hard steps:** the share of pixels with a luminance gradient above 12 levels per pixel.
- **Silhouette error:** the MAE against 100% along the outline.

| | 25% | 50% | 50% + `optics=25%` | 100% |
| --- | --- | --- | --- | --- |
| Day: fine detail | 0.94 | 1.20 | 1.18 | 1.56 |
| Day: hard steps | 1.29% | 1.60% | 1.29% | 1.89% |
| Day: silhouette error | 20.7 | 11.0 | 12.8 | 0 |
| Sunset: fine detail | 1.82 | 2.37 | 2.40 | 3.30 |
| Sunset: hard steps | 3.80% | 6.00% | 5.64% | 6.51% |
| Sunset: silhouette error | 11.9 | 5.7 | 9.4 | 0 |

Visually, the decoupled 50% layer has the soft, continuous billow shading of 25%: no cut-out billow edges and no hard white sheets. It keeps the fine relief of a 50% layer and has smooth, rounded silhouettes. Its silhouette error against 100% is slightly higher than plain 50%, because the fade into the density bands is deliberately as wide as at 25%. A few small steps remain along long, nearly horizontal cloud edges.

GPU cost is the sum of the light pass, resolve and composite, averaged over views 01–07:

| | Day | Sunset |
| --- | --- | --- |
| 50% | 0.656 ms | 0.660 ms |
| 50% + `optics=25%` | 0.686 ms (+0.03) | 0.710 ms (+0.05) |
| 60% | 0.766 ms | 0.754 ms |
| 60% + `optics=25%` | 0.753 ms (−0.01) | 0.787 ms (+0.03) |

The light pass costs 0.10–0.19 ms. The resolve gets cheaper (at 50%, 0.30 → 0.22 ms among the clouds), because most pixels interpolate instead of shading. The whole-frame span differs by −0.3 to +0.6 ms between configurations, which is within run-to-run noise. Draw counts are identical, and the light targets add 2 MiB at 1600×900.

```bash
IGOR_CLOUD_SET="resolution=0.5,optics=25%" IGOR_CLOUD_TREE=1 cargo run --release --locked --offline -p world-client
```
