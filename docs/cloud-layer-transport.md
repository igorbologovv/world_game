# Cloud layer resolution and multiple scattering

Enable Cloud Tree with `IGOR_CLOUD_TREE=1`. Its default now combines the hierarchical surface material with half-resolution rendering, multiple scattering and the [translucent surface band](cloud-transition-altitude.md). Set the options independently through `IGOR_CLOUD_SET`.

| Override | Effect |
| --- | --- |
| `resolution=half` | Rasterize and shade the cloud core, shells and near volume at half the host width and height. Composite at the original host size. |
| `resolution=80%` (or `0.8`) | The same layer at any scale from 25% to 100% of the host. `resolution=half` is 50%. See [Cloud layer resolution scale](cloud-resolution-scale.md). |
| `multiscatter=1` | Exchange scattered sunlight between distributed cloud hierarchy nodes. |
| `resolution=full,multiscatter=0` | Select the original resolution and empirical scattering. |

## Half-resolution layer

Brick selection still uses the host viewport and still runs through the single-pixel surface rasterizer. The half-size targets round up on odd dimensions. The reconstruction combines premultiplied samples, reduces mixing across cloud depth discontinuities, and checks cloud core taps against the full-resolution host depth. Where the host depth is multisampled, it uses the nearest covered sample.

The low-resolution passes respect the nearest host depth in their footprint. The near-volume pass also respects the cloud core depth. The translucent surface band uses core depth to keep separate optical depths in front of and behind the core. The full-resolution composite rejects a shell or volume sample if its interval can extend behind the destination terrain. This protects mixed terrain pixels at the cost of a possible narrow underfill along a foreground depth edge. The game supplies its host depth for sampling.

## Multiple scattering

The reusable prototype graph retains up to 32 distributed light sources. Larger hierarchy nodes have their own source, and smaller nodes contribute their density mass and position moments to their nearest retained ancestor. Four samples of the density field estimate optical thickness between each pair. The GPU attenuates the links by the receiver's extinction and its instance scale. Existing world-cloud shadows reduce the direct sunlight reaching a source.

The graph apportions incident sunlight using the node's projected area and optical thickness, then bounds total incident energy by the projected prototype box. Each source's geometric transfer fractions sum to at most one before visibility and absorption. The four successive bounce passes apply Beer–Lambert transmittance and a 0.94 single-scattering albedo. Only the escaping share of each higher-order bounce contributes to the radiance cache. The shader splits the incident light between resolved node transport and the existing local diffusion estimate. The local estimate receives more weight where a voxel is optically thick, preserving shading from structure below the graph's resolution. Both paths use the existing broad inter-cloud shadow transmission.

The GPU stores the result in local-space probes and the surface, shells and near march sample the interpolated radiance. Small projected clouds blend toward a single representative value. Cache refreshes use the exact local sun vector and external shadow cache, so there are no angular bins. Diffuse exchange runs within each cloud instance. Direct sunlight includes the existing inter-instance occlusion. The finite bounce count and aggregated density approximate transport through very thick clouds.

Use `mat_debug=8` with a surface material to inspect the scattered contribution.

## Reproduce the comparison

The game integration test runs the complete population from ground level to orbit and saves 30-frame timestamp medians and screenshots. These settings disable the later surface band for comparison with the historical measurements below. Cloud placement uses the current terrain clearance calculation.

```bash
for options in 'resolution=full,multiscatter=0' 'resolution=half,multiscatter=0' \
  'resolution=full,multiscatter=1' 'resolution=half,multiscatter=1'; do
  WGPU_BACKEND=vulkan IGOR_CLOUD_TIME_SCALE=0 CLOUD_SUN_SECONDS=0 \
    CLOUD_CAPTURE_SIZE=1600x900 CLOUD_CAPTURE_DIR="target/cloud-layer-transport/$options" \
    IGOR_CLOUD_SET="config=S,material=hierarchical,transition=0,$options" \
    cargo test --release --locked --offline -p world-client \
      cloud_tree_planetary_sweep -- --ignored --nocapture
done
```

Set `CLOUD_CASE=09-orbit CLOUD_SUN_STEP=12` to measure cache refreshes with the sun moving. The test saves a sequence at five-frame intervals.

## GPU and visual results

AMD Radeon RX 6750 XT, Vulkan RADV, 1600×900. The sweeps cover all six population tiers. The orbital view submitted 2,471 clouds and drew 1,972. The original implementation was measured before the changes. Both off is the same renderer configuration with the new options disabled. The table shows median cloud GPU span with counters off, in milliseconds.

| View | Original | Both off | Half only | Scattering only | Both |
| --- | ---: | ---: | ---: | ---: | ---: |
| Ground | 3.898 | 3.941 | 1.766 | 3.837 | 1.957 |
| Ground horizon | 2.782 | 2.788 | 1.199 | 2.752 | 1.328 |
| Ocean | 3.023 | 3.075 | 1.254 | 3.002 | 1.215 |
| Backlit ocean | 7.100 | 7.134 | 3.722 | 6.684 | 3.716 |
| Among clouds | 8.029 | 7.994 | 3.491 | 7.870 | 3.623 |
| Above clouds | 2.643 | 2.734 | 0.937 | 2.624 | 0.971 |
| High altitude | 2.526 | 2.569 | 0.802 | 2.522 | 0.841 |
| Near space | 3.390 | 3.415 | 1.306 | 3.336 | 1.358 |
| Orbit | 1.770 | 1.777 | 0.443 | 1.786 | 0.452 |

With both options enabled, the median reduction across the nine views was **60%** against the original implementation and **60%** against the both-off control. On the fixed-sun orbital view, the half-size core and visibility allocation reduced total measured renderer GPU storage from 546 MiB in the control to 523 MiB with both options. The bake is skipped while the lighting inputs are stable. Half resolution also skips empty shell work and the layer-depth pass when no shell or near volume needs it.

Half resolution retains the soft alpha transition of large edges and removes some subpixel fragments and fine creases. The scattering path redistributes light across broad billows. In the near-space cluster, it lights one side of the main cloud more evenly, which also smooths some of the contrast between its creases. The four settings keep the same extracted geometry. Run-to-run differences in streamed brick selection can occur while approaching dense clouds.

The accelerated orbital run updated the local sun every frame. The times below include the full cloud GPU span and distinguish the scattering bake from the existing shadow bake.

| Configuration | GPU span ms | Shadow bake ms | Scatter bake ms | CPU prepare ms |
| --- | ---: | ---: | ---: | ---: |
| Both off | 2.191 | 0.405 | 0.000 | 5.41 |
| Both on | 1.143 | 0.407 | 0.269 | 5.59 |

The Vulkan occlusion fixture uses an odd-sized host target with a foreground depth edge through a reduced-resolution footprint. It verifies that the resolved core, shells and near-volume colour are occluded by the foreground and that the uncovered cloud silhouette retains intermediate alpha. An additional game sweep exercised both the hierarchical surface and compute shells at 801×451.


## Overlapping surfaces and shells

The recipe raster keeps the nearest surface and the nearest surface from a second instance. Other billows from the first instance already contribute to its material's view column. The resolve keeps each surface's colour, opacity and depth. The composite tests each depth against terrain and places the front surface over the rear using premultiplied radiance.

At a close intersection, the direct and scattered orders use the sum of the local sun column and the cached optical depth from neighbouring clouds. Source radiance blends by optical depth as the two surfaces meet, while the two view transmittances multiply. The transition width follows the volume voxels and the optical footprint. Depth and instance checks fade each silhouette individually, including where the sky behind it is already covered by another cloud.

The surface feather uses the existing view opacity, with the cloud’s life-cycle fade divided out. Dense pixels use a one-pixel support radius and keep more coverage at the edge. Thinner pixels use the wider optical footprint. Both retain the depth and instance checks.

The transition band bins its Gaussian splats into 8×4-pixel tiles. Denser strata have narrower footprints and the dilute exterior keeps its broad footprint. The accumulation normalizes each splat against its original optical weight. It rejects splats hidden by opaque cores or terrain before lighting them, uses the mip-aware sun cone for the soft lighting, and accumulates the optical depth in front of, between and behind the two surfaces. Projection and lighting share one pass. Each stratum still contributes to the band at every shell LOD.

| Diagnostic override | Effect |
| --- | --- |
| `surface_layers=0` | Use the nearest recipe surface alone. |
| `shared_optics=0` | Keep both surfaces with separate lighting and ordered compositing through intersections. |
| `depth_edges=0` | Use the original coverage fade and depth-only front light filter. |
| `shell_opaque_cull=0` | Retain shell splats behind opaque recipe surfaces. |

### Game captures

The game integration sweep exercises the Palm Coast ground, ocean, cloud-level, above-cloud, near-space and orbital views. Run it at both sun positions, followed by the 28-pose ground-to-orbit sweep.

```bash
for sun in 0 19000; do
  for pose in 0 flight; do
    WGPU_BACKEND=vulkan IGOR_CLOUD_TIME_SCALE=0 CLOUD_SUN_SECONDS="$sun" \
      CLOUD_CAPTURE_SIZE=1600x900 CLOUD_CASE="$pose" \
      CLOUD_CAPTURE_DIR="target/cloud-overlap/$sun-$pose" \
      IGOR_CLOUD_SET="resolution=0.5,optics=25%,far_scale=3" \
      cargo test --release --locked --offline -p world-client \
        cloud_tree_planetary_sweep -- --ignored --nocapture
  done
done
```

For separate comparisons, select `CLOUD_CASE=05` and apply one diagnostic override at a time. Compare single-layer and two-layer images with `shared_optics=0` in both. Use `debug=core` to see the shared transport without attenuation from the exterior band. The Vulkan composite tests check the expected premultiplied pixel values and terrain clipping directly.

The transition used the tiled compute path even with the default shell selection. It now allocates its projection buffer for that path. The smaller shell records use 48 bytes per splat, and shell lighting is included in the projection and binning timestamp.

### GPU measurements

AMD Radeon RX 6750 XT, Vulkan RADV, 1600×900, 50% cloud layer, 25% optics and far march at 1/3 scale. The full span and new shell times are 30-frame medians. The preserved baseline logged its shell and point-lighting split in the last reported GPU sample, so the baseline shell column sums those two values.

| Sun and view | Baseline shell and point lighting | Updated shell including lighting | Baseline cloud GPU span | Updated cloud GPU span |
| --- | ---: | ---: | ---: | ---: |
| Day, ground | 5.36 ms | 2.95 ms | 8.92 ms | 7.64 ms |
| Day, ocean | 5.24 ms | 3.52 ms | 8.89 ms | 8.64 ms |
| Day, among clouds | 5.31 ms | 4.30 ms | 9.05 ms | 9.61 ms |
| Day, near space | 0.93 ms | 0.00 ms | 3.75 ms | 1.75 ms |
| Sunset, ground | 4.68 ms | 2.97 ms | 7.99 ms | 7.74 ms |
| Sunset, ocean | 4.99 ms | 3.74 ms | 8.89 ms | 9.32 ms |
| Sunset, among clouds | 5.21 ms | 3.98 ms | 8.33 ms | 8.95 ms |
| Sunset, near space | 0.85 ms | 0.00 ms | 3.55 ms | 1.78 ms |

The second surface raises raster and resolve cost in overlap-heavy views. The corrected shell buffer and the additional surface and visibility targets also increase reported renderer memory. The daytime among-cloud view rose from 578 MiB to 716 MiB after streaming settled. Its instance count fell from 1,119 to 436 as the far field took a larger share.

At 400 km, the near-space view now uses the continuous field alone. In the ascent, the 269 km pose went from 119 instances to 5, and the 428 km pose went from 21 to none. Both poses retain the larger weather structure as smaller projected details merge into the far map.
