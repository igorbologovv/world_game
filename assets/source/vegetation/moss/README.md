# Procedural forest-floor moss

The [Blender generator](../../../../tools/build_moss_assets.py) builds five moss
archetypes for placement on a humid forest floor. Each checked-in GLB uses seed
42. The [gallery](moss_gallery.png) shows cushion, carpet, and patchy across the
top, with clumpy and sparse underneath.

| Preset | Growth habit |
| --- | --- |
| `cushion` | Compact, rounded mounds with tightly overlapping tips |
| `carpet` | A broad, low mat with creeping foliage and a feathered rim |
| `patchy` | An uneven mat with gaps and a few small satellite patches |
| `clumpy` | Taller hummocks with valleys and a broken outline |
| `sparse` | Thin, interrupted growth with open areas and lower shoot density |

## Generate

Run from the repository root with Blender 5.3 and its bundled NumPy.

```sh
blender -b -noaudio --factory-startup --python-exit-code 1 \
  --python tools/build_moss_assets.py -- --seed 42 --preview gallery --samples 40
```

By default the generator writes `moss_<preset>_<seed>.glb` under
`assets/source/vegetation/moss/`. Omit `--preview gallery` for mesh export only.
Use `--output` to redirect experiments or prevent overwriting an existing seed.

- `--preset` chooses an archetype or `all`.
- `--seed` changes the footprint, hummocks, pigment, and shoot layout.
- `--variants` builds consecutive seeds starting from `--seed` for each preset.
- `--density` multiplies the shoot count budget. The default is `1.0` and the
  supported range is `0.25`–`2.5`.
- `--scale` scales the entire patch uniformly. The default is `1.0` and the
  supported range is `0.2`–`3.0`.
- `--preview gallery` renders the first seed from each selected preset.
  `--preview close` renders a close view of the first generated patch.
  `--samples` controls Cycles render samples.

For a close preview and two new cushion variants:

```sh
blender -b -noaudio --factory-startup --python-exit-code 1 \
  --python tools/build_moss_assets.py -- --preset cushion --seed 72 \
  --variants 2 --output target/moss-preview --preview close
```

## Geometry and placement

Seeded, overlapping lobes form the footprint. A warped growth field breaks up
their edges and cuts open gaps. A triangulated mat follows the contour and
tapers to the placement plane. Layered noise builds low hummocks and fine tufts
while varying their pigment. Thousands of short shoots follow the mat's surface
and carry curved, folded moss phyllids. Their density and orientation vary
across the patch. A small embedded normal map gives the exposed mat finer
texture between shoots.

Each GLB is self-contained and has two meshes under a placement root. The mat
is open below and meets the placement plane at local Y = 0 in glTF coordinates.
The seed-42 samples span roughly 35–64 cm across and are authored at source
detail for close inspection, with roughly 125,000–370,000 triangles per patch.
They include vertex colors and standard rough materials. Import a GLB through
Blender's glTF importer to inspect or edit the individual meshes.
