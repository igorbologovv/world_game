# Colibri Cloud Lab V2 — Disney Cloud Dataset

`IGOR_CLOUD_TYPE=disney` renders a single art-directed cloud over Palm Coast. The mode shares the [LES reference-volume renderer](colibri-cloud-lab.md), including the V1, V2, and Reference march, atmospheric sunlight, HDR composition, floating origin, and camera controls. F6 toggles the cloud against the regular scene. The cloud is about 3.3 km ahead of the spawn heading. Look up to frame the deck and top together.

## Download and prepare

**Walt Disney Animation Studios Cloud Data Set**, © 2017 Disney Enterprises, Inc., licensed under CC BY-SA 3.0. The archive attributes the reference photograph to Kevin Udy. Keep the archive's README and the conversion's provenance JSON with redistributed derived volumes or images. [Official dataset](https://www.disneyanimation.com/resources/clouds/) · [License](https://media.disneyanimation.com/uploads/production/data_set_asset/6/asset/License_Cloud.pdf)

The published ZIP is 2,968,485,941 bytes. Its members use 3,508,423,170 bytes on extraction before filesystem overhead. Its SHA-256 is `f7cf130e17b366a08ed038865277ed67dc76f87d1fa6effd21b76aa7294cdccd`. The commands below keep the original VDBs, scenes, reference renders, and derived volumes in the ignored `target/colibri-disney/` directory.

```sh
mkdir -p target/colibri-disney/downloads
curl --fail --location --continue-at - \
  --output target/colibri-disney/downloads/wdas_cloud.zip \
  https://assets.disneyanimation.com/wdas_cloud.zip
unzip -n target/colibri-disney/downloads/wdas_cloud.zip -d target/colibri-disney/downloads
python3 tools/prepare_colibri_disney.py --lod all --inspect
python3 tools/prepare_colibri_disney.py --lod quarter
```

The converter uses Python with NumPy and the OpenVDB Python module (tested with OpenVDB 13). For example, on Arch Linux the `openvdb` and `python-numpy` packages provide the imports used here. On Linux the converter runs with single-CPU affinity to avoid a shutdown crash in the tested OpenVDB Python binding. `--inspect` reads only VDB metadata and can plan the full source without converting it. Convert a different official LOD with `--lod half`, `--lod eighth`, or `--lod sixteenth`. The converter defaults to a 2,048 MiB payload limit and a 2,048-texel axis limit. `--budget-mib` and `--max-axis` configure those limits for other hardware. `--dataset` and `--output-dir` select local directories.

## Sampling and optical scale

The converter reads the named `density` grid, includes its inclusive active bounds and adds one empty voxel on either face of each axis. It reads the linear OpenVDB index-to-world transform to place the cell centers. The Disney source uses Y up. The converter rotates `(x, y, z)` to `(x, -z, y)`, keeping native voxel spacing and reordering sample axes directly. Each tested file matched the expected half-float value in 2,048 random VDB voxel checks, and its six outer faces were zero. There were zero negative density samples in the four converted grids.

The supplied Mitsuba scene sets a density multiplier of 4, albedo 1.0, and a Henyey–Greenstein phase with `g=0.877`. Colibri assigns 8 m per scene unit and uses extinction `4 × density / 8` in m⁻¹, preserving optical depth under rescaling. The active base is around 1,100 m. The quarter-resolution box is **3,333 × 4,100 × 2,267 m**, with 6.67 m voxels and peak extinction of 0.5 m⁻¹.

The file uses the LES 48-byte little-endian layout with magic `COLDIS01`. It stores counts, physical extents, lower altitude, peak position, then a single uncompressed R16Float level in x-fastest order. Each file has an attribution and measurements JSON and a matched camera CSV. Camera and lighting rays clip to the same box and sample the same hardware-trilinear extinction.

V1 uses Colibri's existing point integration and light reuse. V2 and Reference use endpoint integration and a Disney lighting variant. Its direct lobe uses the supplied phase parameter. Two broader scattering orders attenuate more gradually than the direct beam and use the same density. An upward-biased lighting ray adds diffuse fill near overlapping billows. These are local transport approximations within the existing Colibri sky and sunlight. View and lighting sample counts are bounded, with finer light sampling for Reference.

## Launch parameters

```sh
IGOR_CLOUD_TYPE=disney ./run.sh --spawn palm-coast
IGOR_CLOUD_TYPE=disney IGOR_CLOUD_DISNEY_LOD=half ./run.sh --spawn palm-coast
IGOR_CLOUD_TYPE=disney IGOR_CLOUD_RENDERER=reference ./run.sh --spawn palm-coast
```

| Variable | Default | Effect |
| --- | --- | --- |
| `IGOR_CLOUD_TYPE` | Existing cloud selection | Set to `disney` for the isolated Disney cloud. `les` selects the independent scientific reference. |
| `IGOR_CLOUD_DISNEY_LOD` | `quarter` | Selects the converted `full`, `half`, `quarter`, `eighth`, or `sixteenth` source. The chosen native texture must fit the limits. |
| `IGOR_CLOUD_DISNEY_DIR` | `target/colibri-disney/volumes` | Directory containing the converted volumes and their sidecars. |
| `IGOR_CLOUD_DISNEY_BUDGET_MIB` | 2,048 with device-local VRAM telemetry, 256 otherwise | Caps the estimated padded GPU image size. Set a budget suited to the adapter and the scene. |
| `IGOR_CLOUD_RENDERER` | `v2` | Selects `v1`, `v2`, or `reference`. |
| `IGOR_CLOUD_RESOLUTION` | Half screen width and height | Set to `full` for full-screen-resolution marching with the same source voxels. |
| `IGOR_CLOUD_REFERENCE_STEPS` | 384 | Reference view budget from 192 to 768. |
| `IGOR_CLOUD_REFERENCE_SUN_STEPS` | 10 | Reference light quality from 8 to 12, scaled to the Disney cloud's integration length. |
| `IGOR_CLOUD_DEBUG` | Beauty | Supports `density`, `direct`, `optical-depth`, `transmittance`, `raw`, and `samples`. |

Runtime preflight reads the small header and validates dimensions, file length, padded texture budget, and the device's staging-buffer limit before loading the payload. On adapters that expose device-local VRAM usage in Linux sysfs, it also checks image and transient upload space with a 512 MiB scene reserve. The full dense texture exceeds the tested RX 6750 XT's 12 GiB VRAM and its reported 4 GiB single-image resource limit. Full is available for inspection and conversion planning while the four smaller official LODs run natively on that adapter.

## Captures and comparison

```sh
export WGPU_BACKEND=vulkan WGPU_VALIDATION=1 IGOR_POINT_FOREST=0
export IGOR_CLOUD_TYPE=disney
export IGOR_CLOUD_DISNEY_DIR="$PWD/target/colibri-disney/volumes"
export CLOUD_CAPTURE_SIZE=666x360

for level in quarter half eighth sixteenth; do
  IGOR_CLOUD_DISNEY_LOD="$level" IGOR_CLOUD_RENDERER=v2 \
    CLOUD_CAPTURE_DIR="target/colibri-disney/captures/$level-v2" \
    cargo test --release --locked --offline -p world-client \
      cloud_altitude_sweep -- --ignored --nocapture
done
```

The sweep captures the ground, side, overhead, close flyby in motion, peak-density interior, direct sun, backlighting, sunset, a 200 km orbital view, and the supplied Mitsuba pose. Set `CLOUD_CASE=mitsuba-match` to capture just the reference pose or `CLOUD_CASE=flyby,inside` to repeat the close views. Repeat with `IGOR_CLOUD_RENDERER=v1` or `reference` for renderer comparisons. Point-forest rendering was disabled for the GPU benchmark.

The Mitsuba pose uses the supplied origin, aim, up vector, horizontal FOV, original aspect ratio, sun direction, and optical-density scale. The scene keeps Colibri's sky, sun intensity, ocean, terrain and tonemapping. The original Mitsuba render uses a constant blue environment, a directional emitter, a Lambert ground disk and path-traced scattering. Disney publishes a Hyperion image alongside it with additional small-scale definition and smoother indirect lighting. [Disney package README](https://media.disneyanimation.com/uploads/production/data_set_asset/1/asset/Cloud_Readme.pdf)

### Measured results

GPU march timestamps are medians of 20 samples on an AMD Radeon RX 6750 XT with RADV. The target was 666 × 360 and the cloud pass was 333 × 180. The first table uses the regular Vulkan path. Image memory is the Vulkan memory requirement of the matching image descriptor, measured independently of the scene and transient upload.

| Source LOD | Texture x × y × z | Texels, MiB | Vulkan image, MiB | V2 matched, ms | V2 flyby, ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Sixteenth | 128 × 156 × 88 | 3.35 | 3.75 | 5.736 | 4.746 |
| Eighth | 252 × 309 × 172 | 25.55 | 30 | 8.991 | 7.360 |
| Quarter | 500 × 615 × 340 | 199.41 | 220 | 9.001 | 7.717 |
| Half | 996 × 1227 × 678 | 1,580.39 | 1,716 | 9.940 | 8.588 |
| Full | 1989 × 2451 × 1353 | 12,580.73 | 13,037.06 estimated by driver | — | — |

The following quarter-resolution sweep ran with the Khronos validation layer enabled. Times cover the cloud march. They exclude the sky LUT, temporal resolve, composition and scene rendering.

| Pose | V1, ms | V2, ms | Reference, ms |
| --- | ---: | ---: | ---: |
| Ground | 2.664 | 17.121 | 29.580 |
| Side | 2.929 | 20.193 | 27.289 |
| Above | 2.456 | 14.564 | 27.033 |
| Flyby | 1.353 | 12.281 | 21.679 |
| Inside | 0.328 | 6.654 | 17.298 |
| Direct sun | 2.702 | 14.804 | 26.928 |
| Backlit | 2.198 | 15.835 | 27.127 |
| Sunset | 2.431 | 15.443 | 23.902 |
| Orbit | 1.707 | 9.683 | 22.740 |
| Mitsuba match | 2.506 | 16.880 | 25.597 |

- **Silhouette.** At the matched camera, the quarter render and supplied Mitsuba image had 0.984 silhouette intersection over union. The masks use view transmittance below 0.7 in Colibri and an RGB distance above 0.075 from the supplied image's constant background on a 0–1 scale. The broad lobes, scalloped edges and small gaps agree across the matched views.
- **Optical transport.** The initial render reproduced the billow geometry and self-shadowing but its shaded masses were much darker than both Disney images even with the finer Reference march. Keeping the texture, camera and exposure fixed, the broader V2 lighting brought up the sunlit billows and the skirt. The matched render still has flatter dark areas beneath the deck and behind the right lobe. The supplied Hyperion image shows more gradual indirect lighting inside those pockets. The remaining difference tracks the local multiple-scattering approximation and the deliberately different sky and exposure. Thin edges transmit the bright sky, and the backlit and sunset poses show silver and warm rims.
- **View integration.** Repeating the close view in Reference reduced regular contours at fixed LOD. Shifting the V2 and Reference camera partitions per pixel and frame removed the conspicuous bands and left some fine sampling grain at close range. The endpoints stay fixed at the box intersections. The geometry and extinction texture stay fixed between frames.
- **LOD.** Half retains the most fine wisps and small shoulder detail. Quarter is close in the matched framing and offers a substantially smaller allocation. Eighth retains the middle and large billows with softer close details. Sixteenth shows visibly blockier faces and fewer small wisps during the flyby. The inside capture starts at the peak voxel for each level, so the exact interior eye varies with the source grid.

Workspace compilation and release tests passed. The standard `run.sh` launch loaded the native quarter texture and rendered Disney V2. The Vulkan sweeps completed for the four usable LODs, all three quarter renderer modes, and the LES and procedural cumulus regressions. The Khronos layer reported the same `VUID-StandaloneSpirv-None-10684` SPIR-V layout issue across these modes. The converter rejected the native full file before reading its density tree under the tested memory budget, and a 100 MiB runtime test rejected the quarter image before loading the payload.

Local sheets are `target/colibri-disney/quarter-views.jpg`, `reference-comparison.jpg`, and `flyby-comparison.jpg`. Individual captures and the Mitsuba-pose transmittance are in `target/colibri-disney/captures/`.
