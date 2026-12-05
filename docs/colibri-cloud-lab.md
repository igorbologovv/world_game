# Colibri Cloud Lab V1

`IGOR_CLOUD_TYPE=les` places one simulated shallow cumulus cloud about 1.4 km ahead of the Palm Coast spawn, at its original simulation altitudes. The cloud uses the scene's directional sun, optical atmosphere, HDR composition, free camera and floating origin. F6 toggles between the isolated cloud and a clear sky.

## Source and retrieval

Fabian Jakub and Philipp Gregor (2022), *UCLA-LES shallow cumulus dataset with 3D cloud output data*, LMU Munich, Faculty of Physics, DOI `10.57970/5d0k9-q2n86`. The extracted volume is derived from the authors' `shallow_convection_25m_10s_3d.nc` under CC BY 4.0. The converter records the attribution, license, snapshot and derived-volume properties alongside the texture. [LMU dataset](https://opendata.physik.lmu.de/5d0k9-q2n86/) · [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/)

LMU lists a 620,310,103,978-byte NetCDF4/HDF5 archive, a 667 KiB cloud-statistics file, vertical profiles and rendered examples. The archive stores `l` as a contiguous float32 array of shape `(2161, 256, 256, 120)`. Its HDF5 metadata gives the byte offset for each snapshot. The converter validates HTTP `206` and the exact `Content-Range` before reading, even when LMU advertises the full archive size as `Content-Length`. Its default 64 MiB total budget covers one snapshot and the coordinate metadata. Index 430 used 31,529,510 bytes of response bodies, including 31,457,280 bytes for the liquid-water field.

The time series showed 23.6% domain cloud cover at index 720, where no developed component met the separation criteria. At index 430 (4,300 seconds), cover was 7.6% and the selected component contained 1,592 connected liquid cells. The test preserved all cells in the selected component. Disney's alternative dataset is an artistic optical reference under CC BY-SA 3.0. [Disney license](https://media.disneyanimation.com/uploads/production/data_set_asset/6/asset/License_Cloud.pdf)

Run from the repository root.

```sh
python3 -m venv target/colibri-les/venv
target/colibri-les/venv/bin/python -m pip install h5py numpy scipy
target/colibri-les/venv/bin/python tools/prepare_colibri_les.py --index 430 --inspect
target/colibri-les/venv/bin/python tools/prepare_colibri_les.py --index 430
```

`--inspect` reads metadata and prints the planned range size. The converter also accepts `--source /path/to/shallow_convection_25m_10s_3d.nc` for local reads. The outputs are `target/colibri-les/cloud.les` and its provenance sidecar `cloud.json`.

## Physical conversion and texture

The converter labels positive liquid-water cells using six-neighbor connectivity. It selects the component with the largest summed liquid mixing ratio among candidates containing at least 100 cells, spanning at least 250 m between occupied layer centers and fitting three empty source cells of padding on all faces. It reads the 25 m scalar-center grids `xt` and `yt`, the stretched vertical cell centers `zt`, and the actual layer interfaces `zm`. The selected component spans 650 × 650 m horizontally and occupies 11 stretched layers with centers at 829.3–1,169.8 m.

Liquid-water content is `LWC = dn0 × l`, using UCLA-LES's base-state air density `dn0`. The visible-light extinction coefficient in m⁻¹ is

```text
βext = 3 Qext LWC / (4 ρwater re)
Qext = 2,  ρwater = 1000 kg/m³,  re = 10 µm
```

The model uses the geometric-optics limit for droplets larger than visible wavelengths and a uniform droplet effective radius, configurable with `--radius-um`. The supplied `l` field carries the shape and liquid-water variations. [Cloud-droplet extinction model](https://journals.ametsoc.org/view/journals/atsc/aop/JAS-D-22-0047.1/JAS-D-22-0047.1.xml)

The padded box measures **800 × 800 × 579.252 m**, from 717.907 to 1,297.159 m at the box center. Vertical cell overlap conserves column-integrated extinction before quantization and yields 24 uniform 24.14 m layers. The horizontal cells retain their original spacing and ordering. The exported **32 × 32 × 24 R16Float** volume peaks at 0.08718 m⁻¹ with a maximum vertical optical depth of 16.83 before quantization. It contains 49,152 payload bytes (48 KiB) and uses one mip level. Vulkan reports a 65,536-byte image memory requirement on the RX 6750 XT, with 65,536-byte alignment. The existing half-resolution march and temporal buffers total 3.16 MiB at 768 × 432 before allocation alignment.

The 48-byte little-endian header consists of the eight ASCII bytes `COLLES01`, three `u32` counts (x, y, z), three `f32` physical extents in meters, one `f32` lower face altitude in meters and three `f32` coordinates of the peak extinction texel center in box-local meters. The payload is uncompressed IEEE binary16 extinction with x fastest, followed by y and z.

## Launch and captures

```sh
WGPU_BACKEND=vulkan IGOR_CLOUD_TYPE=les \
  cargo run --release --locked --offline -p world-client -- --spawn palm-coast
```

Look up along the Palm Coast spawn heading. Use `IGOR_CLOUD_LES_PATH` for a different file and `IGOR_CLOUD_RENDERER=v1|v2|reference` to select the march. V2 is the default. Camera and light paths intersect the same planet-fixed tangent box and sample the same extinction texture with hardware trilinear filtering. V1 uses its existing point integration and lighting reuse, V2 uses endpoint integration and interpolated light depths, and Reference uses finer sampling and evaluates light at each occupied segment. The step sizes in LES mode follow the physical voxel spacing. The existing atmospheric lighting and composition passes remain in use.

```sh
export WGPU_BACKEND=vulkan WGPU_VALIDATION=1 IGOR_POINT_FOREST=0
export IGOR_CLOUD_TYPE=les IGOR_CLOUD_LES_PATH="$PWD/target/colibri-les/cloud.les"
export CLOUD_CAPTURE_SIZE=768x432

for mode in v1 v2 reference; do
  IGOR_CLOUD_RENDERER="$mode" CLOUD_CAPTURE_DIR="target/colibri-les/$mode" \
    cargo test --release --locked --offline -p world-client \
      cloud_altitude_sweep -- --ignored --nocapture
done

for view in density direct optical-depth transmittance; do
  IGOR_CLOUD_RENDERER=v2 IGOR_CLOUD_DEBUG="$view" CLOUD_CASE=side,above,inside \
    CLOUD_CAPTURE_DIR="target/colibri-les/$view" \
    cargo test --release --locked --offline -p world-client \
      cloud_altitude_sweep -- --ignored --nocapture
done
```

The sweep captures the ground, side, overhead, moving flyby, peak-density interior, direct sun, backlighting and sunset at a solar elevation of 3°. Each beauty folder contains a `poses.csv` with camera and sun coordinates for reuse. Diagnostics bypass temporal accumulation. Density shows peak extinction along the full view ray, with white at 0.1 m⁻¹. Direct illumination shows the opacity-weighted single-scattering contribution. Optical depth visualizes opacity-weighted sun-path depth using `1 − exp(−0.2 τsun)`. Transmittance shows remaining view transmission, subject to the selected integrator's early stop.

## Independent comparison

```sh
target/colibri-les/venv/bin/python -m pip install mitsuba
target/colibri-les/venv/bin/python tools/render_colibri_les_reference.py \
  target/colibri-les/cloud.les target/colibri-les/v2/poses.csv
```

Mitsuba 3 runs its CPU volumetric path integrator over the exact exported voxels, including their half-float quantization. It uses matched cameras and solar directions, a Henyey–Greenstein phase with `g = 0.80`, single-scattering albedo 0.999 and up to 96 path events. The setup uses a directional sun and constant environment. The comparison covers geometry and broad light-transport features. Exposure, atmosphere, background and phase approximations differ from Colibri. [Mitsuba grid-volume documentation](https://mitsuba.readthedocs.io/en/stable/src/generated/plugins_volumes.html#grid-based-volume-data-source-gridvolume)

The matched Mitsuba ground, side and backlit views reproduce the main silhouette, the small optically thin lobe and the concentrated backlit rim. V2 and Reference show stronger contrast across the side-facing core in the captured scene. The Mitsuba renders were 768 × 432 with 256 samples per pixel for the ground and side and 96 for overhead and backlighting.

## Vulkan results

RX 6750 XT, RADV 26.3.1, 768 × 432 output and a 384 × 216 cloud buffer. Each entry is the median of 20 GPU timestamps in milliseconds for the cloud march. Atmosphere LUT generation, temporal resolve, composition and scene rendering are outside these timestamps.

| Pose | V1 | V2 | Reference |
| --- | ---: | ---: | ---: |
| Ground | 0.220 | 0.891 | 2.934 |
| Side | 0.259 | 0.948 | 3.833 |
| Above | 0.184 | 0.614 | 2.068 |
| Close flyby | 0.233 | 0.801 | 3.463 |
| Inside | 0.116 | 0.379 | 1.651 |
| Direct sunlight | 0.214 | 0.887 | 2.790 |
| Backlit | 0.261 | 1.130 | 3.945 |
| Sunset | 0.247 | 0.937 | 3.773 |

The simulated field gives Colibri a coherent cumulus silhouette, self-shadowed core, translucent wisps and a bright backlit rim. V1 fills in more of the shadowed interior. V2's RGB RMS difference from Reference is 0.0047 from the side and 0.0142 from above on 0–1 screenshot values over pixels with peak extinction above 0.01 m⁻¹. The thin layer shapes and voxel-scale features are visible at close range. The overhead V2 view shows some blocky lighting contours that soften in Reference. At the peak-density viewpoint the median diagnostic view transmission was approximately 0.003. These results cover one early shallow cumulus and its lighting over the Palm Coast scene.

The workspace all-targets check, release workspace tests, interactive Palm Coast launch and all three LES Vulkan sweeps completed. Existing procedural cumulus V1 and V2 also rendered in regression runs. The Khronos validation layer emitted `VUID-StandaloneSpirv-None-10684` for SPIR-V layout decorations in both LES and procedural cumulus runs. All capture and pipeline checks completed with that shared validation issue present. Bevy's normal interactive launch loaded the LES volume and V2 pipeline without a renderer error.

Generated textures, screenshots and Mitsuba outputs are under the ignored `target/colibri-les/` directory.
