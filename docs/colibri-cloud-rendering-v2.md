# Colibri Cloud Rendering V2

The continuous cumulus field uses V2 when launched with `IGOR_CLOUD_TYPE=cumulus`. Colibri's weather, GPU atmospheric cache, liquid morphology, and Bevy optical atmosphere still provide the inputs. V2 reconstructs opacity and cloud lighting from those inputs. The previous renderer and the high-sample reference are available for matched comparisons.

```sh
IGOR_CLOUD_TYPE=cumulus ./run.sh --spawn palm-coast
IGOR_CLOUD_TYPE=cumulus IGOR_CLOUD_RENDERER=v1 ./run.sh --spawn palm-coast
IGOR_CLOUD_TYPE=cumulus IGOR_CLOUD_RENDERER=reference ./run.sh --spawn palm-coast
```

## What the V1 comparisons showed

The initial Vulkan diagnostics changed one factor at a time with the weather clock frozen. Each comparison used the same camera, resolution, solar direction, and initial weather. Image differences below are RGB RMS on 0–1 screenshot values. The high-pass measurement is the mean absolute four-neighbor luma Laplacian over the same rectangular region of cloud tops.

| Isolated change | Above-layer RMS | Backlit RMS | Observation |
| --- | ---: | ---: | --- |
| Quarter view spacing, same morphology filter | 0.0139 | 0.0044 | High-pass luma fell from 0.0141 to 0.0090 and much of the stair-stepping disappeared. Phase jitter and temporal filtering had been spreading longitudinal undersampling into visible grain |
| Ten solar taps in the original shadow integral | 0.0132 | 0.0305 | Shadow placement and silver lining changed, especially with a long solar path through the layer |
| Recompute lighting at every occupied step | 0.0021 | 0.0038 | Hard reuse boundaries were a secondary effect in these poses |
| Angular pixel footprint without the longitudinal LOD term | 0.0182 | 0.0148 | Cross-section and step distance selected different noise bands. The change alone exposed additional grain |
| Bypass temporal resolve | 0.0071 | 0.0055 | Above-layer high-pass luma increased to 0.0162. V1 history suppresses some noise but leaves the underlying sampling error |
| Bilinear upsampling without the depth gate | 0.0008 | <0.0001 | The gate had negligible effect on these mostly open-sky cloud pixels |
| Transmittance cutoff 0.0001 instead of 0.008 | 0.0006 | 0.0052 | Early termination was a minor contributor. A cutoff of 0.008 bounds the remaining view weight by 0.8% |
| Remove the V1 multiple-scattering term | 0.0629 | 0.0473 | Above-layer mean luma fell from 0.704 to 0.631. The nearly isotropic fill was a major contributor to the flat bright appearance |

The denser view and sun probes cost 4.77 ms and 3.00 ms respectively in the above-layer pose, compared with 1.44 ms for V1 on the RX 6750 XT. The adaptive production path and the reference mode were developed separately from these probes. V1's weather and morphology inputs were held fixed throughout.

A separate cloud-flight comparison isolated a thin colored horizon line. The line persisted with bilinear upsampling, was absent from accumulated transmittance, and disappeared when the cloud aerial-perspective calculation was bypassed. The cloud aerial LUT ratio changed direction at the ground tangent. V2 uses a smoothly blended four-tap air-mass integral in that small angular region. The Bevy sky and atmospheric LUT remain in use.

## Integration and filtering

The march uses the projected angular width of a cloud pixel to filter the existing density field. The integration step size is independent of this filter. A geometric step floor covers long shell intersections with a bounded budget. Smooth segments use fewer samples, regions outside the local atmospheric profile skip ahead, and a midpoint probe can subdivide a candidate that crosses an extinction transition or could conceal a narrow cloud. The reference samples a finer partition and evaluates transport at each occupied segment.

For endpoint extinction `a` and `b` over length `ds`, the segment integrates optical depth as `0.5 * (a + b) * ds`. The opacity contribution is evaluated with Beer–Lambert transmission and radiance is sampled at the extinction centroid. Endpoint density is reused in the next segment. This preserves the optical thickness of linear density when a segment is split and avoids assigning all its opacity to a jittered point.

The cloud depth used for reprojection and composition is estimated from the first 52% of opacity on a ray. Farther lobes can still contribute light. Temporal resolve checks historical depth and scene occlusion, clamps history to its current neighborhood, and gives less history weight to rapidly changing coverage. Depth-aware bilinear composition keeps fractional coverage at cloud edges and checks the full-resolution scene before admitting a cloud sample. Orbit uses the analytic shell and smooth filtering of the existing subpixel occupancy field.

## Light transport and reuse

The solar integral samples the first 2.4 km more closely to resolve shadowing within and between billows. Remaining solar distance uses wider filter footprints that estimate coverage over separated clouds. The reference gives each solar interval a budget of 8–12 taps. Production uses three precomputed, near-biased Gauss–Legendre nodes locally and one or two wider remote taps. It reuses nearby atmospheric coefficients and evaluates the solar and sky optical depths at shared points along a view ray. It interpolates optical depth between those points and exponentiates after interpolation. This avoids holding the entire lighting result flat between updates.

Direct sunlight uses the existing atmospheric transmittance LUT and an anisotropic droplet phase approximation. Broader phase functions with successively longer attenuation lengths approximate higher scattering orders. Their difference terms vanish in clear air. An upward optical-depth estimate attenuates diffuse sky light and the local escape term in dense interiors. Surface bounce remains a smaller contribution near the base. The volume uses the same extinction in sunlight and view integration.

The optical-depth evaluator is a function of planet-fixed position, the atmospheric endpoints, and solar direction. A sparse reusable implementation could store light-space bricks, keyed by weather-cache epoch and solar orientation. A 32 km tile with 250 m spacing and 16 vertical samples would take 512 KiB at R16F before filtering and metadata. The 3,389.5 km radius planet would require roughly 74 GB to store that spacing globally. A 0.25° solar change shifts a shadow sample almost 200 m along a 45 km path, enough to affect the near-resolved billow lighting. A sparse cache would therefore need bounded near-field bricks, incremental invalidation, and a wider analytic term for the distance beyond them. V2 keeps the angular integration on demand and shares nearby evaluations within a ray. It adds zero persistent optical-depth cache bytes and no rebuild pass. At 768×432 the existing half-resolution HDR march and ping-pong history use about 3.16 MiB. The atmospheric and morphology textures keep their original allocation.

## Launch settings and diagnostics

| Variable | Default | Values |
| --- | --- | --- |
| `IGOR_CLOUD_TYPE` | Existing Atmospheric Field selection | `cumulus` enables the continuous cumulus family and the renderers on this page |
| `IGOR_CLOUD_RENDERER` | `v2` for cumulus | `v1`, `v2`, `reference` |
| `IGOR_CLOUD_RESOLUTION` | Half width and height | `full` for a native-resolution comparison |
| `IGOR_CLOUD_REFERENCE_STEPS` | 384 | 192–768 view segments per shell intersection |
| `IGOR_CLOUD_REFERENCE_SUN_STEPS` | 10 | 8–12 solar taps per near and remote interval combined |
| `IGOR_CLOUD_DEBUG` | Beauty and temporal resolve | `density`, `optical-depth`, `direct`, `transmittance`, `raw`, `samples` |
| `IGOR_CLOUD_PROBE` | No experimental override | V1 accepts `step`, `sun`, `reuse`, `footprint`, `temporal`, `upscale`, `cutoff`, `multiple`. V2 also accepts `upscale` and `aerial` for isolating the horizon |

The diagnostic views bypass temporal accumulation. Density shows peak extinction along each ray. Optical depth and direct illumination show opacity-weighted solar values. Transmittance shows remaining view transmission, and raw shows the pre-resolve beauty output. The sample view encodes view density evaluations in red with a scale of 768 and lighting taps in green with a scale of 4096. V2 counts both solar and diffuse-sky taps. The capture test disables tonemapping and bloom for this view so counts can be recovered by decoding sRGB and multiplying by the scales.

## Repeat the matched sweeps

```sh
cargo check --locked --offline --workspace --all-targets
cargo test --release --locked --offline --workspace

for mode in v1 v2 reference; do
  WGPU_BACKEND=vulkan IGOR_CLOUD_TYPE=cumulus IGOR_CLOUD_RENDERER="$mode" \
    CLOUD_CAPTURE_SIZE=768x432 CLOUD_VOLUMETRIC_ONLY=1 CLOUD_CAPTURE_DIR="target/cloud-render-$mode" \
    cargo test --release --locked --offline -p world-client cloud_altitude_sweep -- --ignored --nocapture
done
```

The sweep includes stationary ground, flight, grazing, above-layer, in-cloud, backlit and orbital poses, then runs the existing moving-camera flyover and 12 km passage. `CLOUD_CASE` takes a comma-separated list of pose substrings. Use `CLOUD_CASE=moving` to run the two moving sequences separately and `CLOUD_CASE=sunset` for the same coastal sunset camera and solar angle in each renderer.

## Measured output

These are median GPU march timestamps in milliseconds on an AMD Radeon RX 6750 XT with RADV. All views use a 768×432 target and a 384×216 cloud buffer. The benchmark excludes scene rendering and the atmosphere LUT passes.

| Stationary pose | V1 | V2 | Reference |
| --- | ---: | ---: | ---: |
| Orbit | 0.233 | 1.430 | 7.266 |
| 34 km altitude | 0.606 | 5.779 | 8.983 |
| Above the layer | 1.425 | 6.115 | 9.569 |
| Inside the layer | 0.964 | 3.062 | 8.906 |
| Ground looking up | 2.406 | 7.290 | 11.985 |
| Palm Coast shoreline | 1.234 | 6.596 | 11.341 |
| Backlit | 1.868 | 4.522 | 9.880 |
| Silver lining | 1.875 | 4.984 | 10.460 |
| Dense cloud core | 1.773 | 6.348 | 10.154 |
| Grazing | 2.056 | 6.617 | 10.567 |
| Cloud-level flight | 2.372 | 6.695 | 11.327 |

The sunset march averaged 1.642 ms in V1, 7.961 ms in V2, and 11.090 ms in the reference. The moving passage averaged 1.988, 5.693, and 9.922 ms respectively. The atmospheric cache update averaged 0.055 ms in the V2 moving run. Its two endpoints occupy 4,194,240 bytes, and the static morphology textures occupy 10,785,352 bytes.

The rounded median sample counts below are over pixels that sampled liquid density. Each cell reports view density evaluations followed by light-path taps. Counts exclude weather lookups in clear space. V1 includes solar taps. V2 and the reference include solar and sky taps.

| Pose | V1 view / light | V2 view / light | Reference view / light |
| --- | ---: | ---: | ---: |
| Above the layer | 44 / 4 | 88 / 20 | 166 / 131 |
| Ground looking up | 32 / 15 | 65 / 31 | 137 / 479 |
| Grazing | 65 / 4 | 88 / 16 | 221 / 83 |

The matched above-layer crop had high-pass luma of 0.0139 in V1, 0.0071 in V2, and 0.0089 in the reference. V2 also removed the colored line from the dense part of the cloud-flight horizon. The backlit views retain bright thin rims and show shadow on the adjacent billows. Fully immersed viewpoints can still lose visibility, and broad weather bands remain visible from orbit.
