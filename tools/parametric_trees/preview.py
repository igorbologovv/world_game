"""Render comparison JPEGs in headless Blender using transient triangle surfaces."""

import argparse
import hashlib
import sys
import tempfile
from collections import defaultdict
from pathlib import Path

import bmesh
import bpy
import numpy as np
from mathutils import Vector
from PIL import Image, ImageDraw, ImageFont

sys.dont_write_bytecode = True
sys.path.insert(0, str(Path(__file__).resolve().parent))
from segments import load_result, tube_surfaces


def to_blender(vectors):
    return vectors[..., [0, 2, 1]] * [1, -1, 1]


def material(name, color, emissive=False):
    result = bpy.data.materials.new(name)
    result.diffuse_color = (*color, 1.0)
    result.use_nodes = True
    shader = result.node_tree.nodes.get("Principled BSDF")
    shader.inputs["Base Color"].default_value = (*color, 1.0)
    if emissive:
        shader.inputs["Emission Color"].default_value = (*color, 1.0)
        shader.inputs["Emission Strength"].default_value = 1.0
    return result


def import_tree(tree, result):
    path = (result / tree["source_glb"]).resolve()
    if hashlib.sha256(path.read_bytes()).hexdigest() != tree["source_sha256"]:
        raise ValueError(f"{path} differs from the original conversion input")
    bpy.ops.import_scene.gltf(filepath=str(path))
    originals = [obj for obj in bpy.context.scene.objects if obj.type == "MESH"]
    source_materials = {
        record["material_id"]: bpy.data.materials.get(record["name"] or "")
        for record in tree["wood_materials"]
    }
    names = {record["name"] for record in tree["wood_materials"]}
    if any(item is None for item in source_materials.values()) or len(names) != len(source_materials):
        raise ValueError("Blender preview requires distinct, named wood materials")

    wood, foliage = [], []
    for obj in originals:
        slot_is_wood = [slot.material is not None and slot.material.name in names
                        for slot in obj.material_slots]
        if all(slot_is_wood) and slot_is_wood:
            wood.append(obj)
        elif not any(slot_is_wood):
            foliage.append(obj)
        else:
            for is_wood, collection in [(True, wood), (False, foliage)]:
                copy = obj.copy()
                copy.data = obj.data.copy()
                bpy.context.collection.objects.link(copy)
                mesh = bmesh.new()
                mesh.from_mesh(copy.data)
                bmesh.ops.delete(
                    mesh, geom=[f for f in mesh.faces if slot_is_wood[f.material_index] != is_wood],
                    context="FACES",
                )
                mesh.to_mesh(copy.data)
                mesh.free()
                collection.append(copy)
    points = np.array([obj.matrix_world @ vertex.co for obj in originals for vertex in obj.data.vertices])
    return originals, wood, foliage, source_materials, points.min(axis=0), points.max(axis=0)


def make_surface(name, segments, uv, materials, sides):
    batches = defaultdict(list)
    for material_id, points, faces, texcoords in tube_surfaces(segments, uv, sides):
        batches[material_id].append((points, faces, texcoords))
    objects = []
    for material_id, parts in batches.items():
        vertices, polygons, coords = [], [], []
        offset = 0
        for points, faces, texcoords in parts:
            vertices.append(points)
            polygons.append(faces + offset)
            coords.append(texcoords)
            offset += len(points)
        mesh = bpy.data.meshes.new(name)
        positions = to_blender(np.vstack(vertices)).astype(np.float32)
        mesh.from_pydata(positions, [], np.vstack(polygons))
        mesh.update()
        mesh.materials.append(materials[material_id])
        mesh.polygons.foreach_set("use_smooth", np.ones(len(mesh.polygons), dtype=bool))
        normals = np.empty((len(positions), 3), dtype=np.float32)
        mesh.vertices.foreach_get("normal", normals.ravel())
        _, shared = np.unique(positions, axis=0, return_inverse=True)
        averaged = np.column_stack([np.bincount(shared, weights=axis) for axis in normals.T])
        averaged /= np.maximum(np.linalg.norm(averaged, axis=1, keepdims=True), 1e-8)
        mesh.normals_split_custom_set_from_vertices(averaged[shared])
        loops = np.empty(len(mesh.loops), dtype=np.int32)
        mesh.loops.foreach_get("vertex_index", loops)
        mapped = np.vstack(coords)[loops]
        mapped[:, 1] = 1 - mapped[:, 1]  # Match Blender's glTF texture convention.
        mesh.uv_layers.new(name="UVMap").uv.foreach_set("vector", mapped.astype(np.float32).ravel())
        obj = bpy.data.objects.new(name, mesh)
        bpy.context.collection.objects.link(obj)
        objects.append(obj)
    return objects


def make_skeleton(segments, height):
    curve = bpy.data.curves.new("Extracted centerlines", "CURVE")
    curve.dimensions = "3D"
    curve.bevel_depth = height * .0014
    curve.bevel_resolution = 2
    for segment in segments:
        spline = curve.splines.new("POLY")
        spline.points.add(1)
        for point, position in zip(spline.points, (segment.start, segment.end)):
            point.co = (*to_blender(position), 1)
    curve.materials.append(material("Skeleton", (.022, .095, .15), emissive=True))
    obj = bpy.data.objects.new(curve.name, curve)
    bpy.context.collection.objects.link(obj)
    return [obj]


def setup(size, height, samples):
    scene = bpy.context.scene
    scene.world = bpy.data.worlds.new("Studio")
    scene.world.use_nodes = True
    scene.world.node_tree.nodes["Background"].inputs[0].default_value = (.31, .32, .35, 1)
    scene.world.node_tree.nodes["Background"].inputs[1].default_value = .68
    for pos, power in [((-1.4, -2.0, 1.45), 105), ((1.2, .8, 1.12), 150)]:
        location = Vector(pos) * height
        bpy.ops.object.light_add(type="AREA", location=location)
        light = bpy.context.object
        light.data.energy = power * height ** 2
        light.data.shape = "DISK"
        light.data.size = height
        light.rotation_euler = (Vector((0, 0, height / 2)) - location).to_track_quat("-Z", "Y").to_euler()
    bpy.ops.object.camera_add()
    scene.camera = bpy.context.object
    scene.camera.data.type = "ORTHO"
    scene.camera.data.clip_end = max(height * 20, 100)
    scene.render.engine = "CYCLES"
    scene.cycles.samples = samples
    scene.cycles.use_denoising = True
    scene.render.resolution_x, scene.render.resolution_y = size
    scene.render.resolution_percentage = 100
    scene.render.film_transparent = True
    scene.render.image_settings.file_format = "PNG"
    return scene


def camera(scene, focus, direction, scale):
    look = Vector(direction).normalized()
    scene.camera.location = Vector(focus) + look * (scale * 2.5)
    scene.camera.rotation_euler = (-look).to_track_quat("-Z", "Y").to_euler()
    scene.camera.data.ortho_scale = scale


def contact_sheet(scene, rows, models, visible, clay, destination, temporary):
    width, height = scene.render.resolution_x, scene.render.resolution_y
    label_height = 30
    panel_height = height + label_height
    result = Image.new("RGB", (len(visible) * width, len(rows) * panel_height), "#e8ebe8")
    draw = ImageDraw.Draw(result)
    font = ImageFont.load_default(size=17)
    for row_id, pose in enumerate(rows):
        camera(scene, *pose)
        for col_id, (label, objects, neutral) in enumerate(visible):
            for obj in models:
                obj.hide_render = obj not in objects
            scene.view_layers[0].material_override = clay if neutral else None
            path = temporary / "panel.png"
            scene.render.filepath = str(path)
            bpy.ops.render.render(write_still=True)
            with Image.open(path) as raw:
                tile = raw.convert("RGBA")
                x, y = col_id * width, row_id * panel_height
                result.paste(tile, (x, y + label_height), tile)
                draw.rectangle((x, y, x + width - 1, y + label_height - 1), fill="#263832")
                draw.text((x + 11, y + 6), label, font=font, fill="#ffffff")
    result.save(destination, quality=91, optimize=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("result", type=Path)
    parser.add_argument("--baseline", type=Path)
    parser.add_argument("--samples", type=int, default=16)
    args = parser.parse_args(sys.argv[sys.argv.index("--") + 1:])
    bpy.ops.wm.read_factory_settings(use_empty=True)
    tree, segments, uv = load_result(args.result)
    original, wood, foliage, materials, low, high = import_tree(tree, args.result)
    height = high[2] - low[2]
    base = to_blender(next(s.start for s in segments if s.parent_id == tree["root_parent_id"]))
    skeleton = make_skeleton(segments, height)
    cylinders = make_surface("Tapered segments", segments, uv, materials, 16)
    models = set(original + wood + foliage + skeleton + cylinders)
    clay = material("Neutral wood", (.065, .088, .078))
    scene = setup((380, 425), height, args.samples)
    center = (high + low) / 2
    scale = np.ptp([low, high], axis=0).max() * 1.30
    front = (1.1, -1.65, .21)
    back = (-1.6, -.85, .32)
    with tempfile.TemporaryDirectory(prefix="parametric-preview-") as directory:
        temporary = Path(directory)
        contact_sheet(scene, [(center, front, scale), (center, back, scale)], models, [
            ("Original tree", original, False), ("Original wood", wood, True),
            ("Extracted skeleton", skeleton, False), ("Tapered reconstruction", cylinders, True),
            ("Textured + original foliage", cylinders + foliage, False),
        ], clay, args.result / "comparison.jpg", temporary)
        detail = (base + np.array([0, 0, height * .29]), front, height * .40)
        contact_sheet(scene, [detail], models, [
            ("Original bark UVs", wood, False), ("Reconstructed bark UVs", cylinders, False),
            ("Reconstructed wood", cylinders, True),
        ], clay, args.result / "bark-detail.jpg", temporary)
        if args.baseline:
            _, comparison, comparison_uv = load_result(args.baseline)
            adtree_cylinders = make_surface("AdTree segments", comparison, comparison_uv, materials, 8)
            models.update(adtree_cylinders)
            contact_sheet(scene, [(center, front, scale)], models, [
                ("Original wood", wood, True), ("GLB tube extraction", cylinders, True),
                ("AdTree point-cloud fit", adtree_cylinders, True),
            ], clay, args.result / "adtree-comparison.jpg", temporary)


if __name__ == "__main__":
    main()
