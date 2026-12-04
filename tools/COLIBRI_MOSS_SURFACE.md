# Colibri continuous moss surface

The moss prototype is a companion to `colibri_surface_compiler.py`. It builds four continuous 5 × 5 metre Blender scenes with 30%, 60%, 90% and 98% target coverage. They use the same metre-space terrain and growth fields, with a different colonization threshold for each coverage level. Coverage is measured on a regular 512 × 512 sample grid at the threshold. The visible transition extends on either side of that threshold.

The near meshes combine creeping moss with overlapping lateral leaves and upright moss with fine stems and curved leaf clusters. The substrate supplies the continuous canopy beneath them, with centimetre-scale terrain relief and a periodic millimetre-scale detail tile. Continuous vertex pigment carries the coverage transitions across that tile. Intact leaves, twigs, stones and decomposing fragments use the same placement fields throughout the surface. The two lower LODs retain the bed and progressively reduce the vegetation and litter geometry.

## Run in Blender

From the repository root, build the prototype with Blender 5.3 and its bundled NumPy.

```sh
blender -b -noaudio --factory-startup --python-exit-code 1 \
  --python tools/colibri_moss_surface.py -- --seed 238061

blender -b -noaudio target/colibri-moss-surface/colibri_moss_surface.blend \
  --python-exit-code 1 --python tools/colibri_moss_surface.py -- \
  --preview macro --profile 90 --lod 0

blender -b -noaudio target/colibri-moss-surface/colibri_moss_surface.blend \
  --python-exit-code 1 --python tools/colibri_moss_surface.py -- --export
```

The Python entry points are `compile_surface(output, seed)`, `render_surface(output, profile, view, lod, samples, scale)` and `export_surface(output, lods)`. The available views are `coverage`, `ground`, `grazing`, `macro` and `shoot_detail`. Each scene has the three LOD collections and the same set of camera views.

## Use the descriptions and meshes

`colibri_moss_description.py` has the field and placement logic with no Blender dependency. `moss_descriptions.json` records the seed, thresholds, morphotype parameters, LOD rules and schemas for the little-endian shoot and litter streams. These streams contain placement records. The Blender compiler expands them into indexed triangles. The fields and records can be cached or reconstructed separately from the meshes.

Each LOD GLB pack has four sets of meshes for the four coverage profiles. The gallery node transforms separate the surfaces for inspection. The underlying vertex positions use a local 5 × 5 metre footprint with glTF Y up. The profile, LOD and shadow policy are recorded in node extras. The moss shoots and decomposing fragment meshes have shadow-ray visibility disabled in Cycles and carry `cast_shadows: false` for consumers that honor this metadata. The terrain and intact litter keep their ordinary shadow behavior.

The three shared 4096 × 4096 atlases are base color, tangent-space normal and ORM. Texture cavity occlusion is stored in ORM red. The scalar `_AO` attribute carries ambient contact visibility. The studio lighting is used for preview renders. The three self-contained GLBs embed identical atlases that can share a material and texture allocation after import.

`moss_build.json` records description, atlas, mesh generation and Blender save times. `moss_export.json` reports triangle counts and the actual glTF position, normal, tangent, UV, tint and AO buffer sizes, with index bytes tracked separately. The listed BC texture budget is an estimate for a future compressed import.
