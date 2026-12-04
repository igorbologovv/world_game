# Colibri Surface Compiler

The prototype runs in Blender 5.3 with Blender's bundled Python and NumPy. Its source file contains the **Colibri Source Library** scene with 38 reusable assets and the **Colibri Patches** scene with 20 one-metre compositions. Switch between the three patch collections to compare LODs in the same layout.

## Generate, inspect, and export

Run these commands from the repository root. The default seed is `238061`. Pass another integer to build a different library and set of patches.

```sh
blender -b --factory-startup --python-exit-code 1 \
  --python tools/colibri_surface_compiler.py -- --seed 238061

blender -b target/colibri-surface/colibri_surface_library.blend --python-exit-code 1 \
  --python tools/colibri_surface_compiler.py -- --preview gallery --lod 0

blender -b target/colibri-surface/colibri_surface_library.blend --python-exit-code 1 \
  --python tools/colibri_surface_compiler.py -- --export
```

Add `--output PATH` to change the artifact directory. Use `--preview sources` to render the asset library or `--preview detail --patch 3 --lod 0` for one patch. Use `--export --patch 3 --lod 0` to write the selected combined mesh as a standalone GLB with its node at the origin.

The Python entry points are `prepare(output, seed)`, `add_patches(state, start, stop)`, and `save_source(state)`. `render_preview(output, detail_patch, source, lod)` and `export_packs(output, patch, lod)` also work from a loaded source file.

## Use the meshes

Each LOD pack has 20 meshes and one opaque, double-sided PBR material shared across the pack. The scene nodes form a gallery for inspection. Each mesh is already in its local one-metre footprint, centered horizontally at ground level, with glTF Y up. Use the mesh and the consumer's instance transforms when drawing batches keyed by `patch_id` and LOD. The manifest maps those keys to mesh names and triangle counts. The GLBs embed the same three 2048 × 2048 maps, so an importer can reuse the textures and material across packs.

The base-color atlas is sRGB. The tangent-space normal and ORM atlases are linear. The ORM channels hold texture-scale occlusion, roughness and metallic, respectively. `COLOR_0` supplies per-placement tint, and the optional scalar vertex attribute `_AO` supplies ray-baked contact visibility in the combined geometry. Apply both AO factors to ambient or indirect lighting in a custom renderer. The baked data contains only ambient visibility. Preview lighting comes from the Blender studio scene.

The soil surface is part of each combined mesh. LODs reduce asset topology and retain progressively fewer of the smallest placements, while sharing the same atlas and the transforms of retained assets. Spatial fields control damp moss, leaf litter, plant colonies and gravel, and the seed also determines each placement's orientation, scale and tint.
