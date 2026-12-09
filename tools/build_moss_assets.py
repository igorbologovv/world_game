"""Build seeded, metre-scale moss patches with Blender's bundled Python."""

import argparse
from dataclasses import dataclass
from pathlib import Path
import sys

import bpy
from mathutils import Vector
import numpy as np

sys.path.insert(0, str(Path(__file__).resolve().parent))
from colibri_moss_description import ease, noise


ROOT = Path(__file__).resolve().parents[1]
OUTPUT = ROOT / "assets/source/vegetation/moss"
DEFAULT_SEED = 42
FELT_TILE_METRES = 0.047


@dataclass(frozen=True)
class Preset:
    width: float
    depth: float
    relief: float
    density: float
    upright: float
    # Each ellipse is (center x, center y, radius x, radius y) in patch coordinates.
    lobes: tuple
    gaps: tuple = ()


PRESETS = {
    "cushion": Preset(0.39, 0.30, 0.046, 0.82, 0.79, (
        (-0.25, -0.02, 0.69, 0.78), (0.36, 0.23, 0.49, 0.58),
        (0.43, -0.39, 0.34, 0.37),
    )),
    "carpet": Preset(0.60, 0.37, 0.012, 0.76, 0.16, (
        (-0.38, 0.05, 0.57, 0.61), (0.07, -0.17, 0.61, 0.63),
        (0.54, 0.20, 0.44, 0.53), (-0.13, 0.54, 0.36, 0.34),
    )),
    "patchy": Preset(0.51, 0.37, 0.021, 0.72, 0.37, (
        (-0.48, 0.13, 0.43, 0.73), (-0.05, 0.37, 0.56, 0.42),
        (0.30, -0.19, 0.55, 0.55), (0.83, 0.30, 0.22, 0.30),
    ), ((-0.09, -0.01, 0.18, 0.25), (0.39, 0.19, 0.16, 0.19))),
    "clumpy": Preset(0.48, 0.39, 0.058, 0.71, 0.62, (
        (-0.58, -0.13, 0.41, 0.58), (-0.28, 0.36, 0.40, 0.50),
        (0.24, 0.16, 0.43, 0.55), (0.55, -0.40, 0.41, 0.36),
        (0.76, 0.34, 0.22, 0.25),
    ), ((-0.12, -0.34, 0.11, 0.25),)),
    "sparse": Preset(0.54, 0.40, 0.015, 0.49, 0.29, (
        (-0.57, -0.13, 0.38, 0.48), (-0.30, 0.29, 0.37, 0.39),
        (0.21, -0.37, 0.40, 0.28), (0.44, 0.21, 0.25, 0.37),
        (0.81, 0.41, 0.15, 0.17), (0.78, -0.35, 0.16, 0.13),
    ), ((-0.43, 0.08, 0.13, 0.19), (0.16, -0.26, 0.12, 0.095),
        (0.63, 0.13, 0.12, 0.15))),
}


def linear_color(hex_rgb):
    srgb = np.array(tuple(bytes.fromhex(hex_rgb)), dtype=np.float32) / 255
    return np.where(srgb <= 0.04045, srgb / 12.92, ((srgb + 0.055) / 1.055) ** 2.4)


def blend(a, b, weight):
    return a + (b - a) * np.asarray(weight)[..., None]


class Patch:
    def __init__(self, preset, seed):
        self.preset = preset
        self.seed = seed
        rng = np.random.default_rng(seed)
        self.lobes = self.vary_ellipses(preset.lobes, rng)
        self.gaps = self.vary_ellipses(preset.gaps, rng)
        self.growth_color = blend(linear_color("66832b"), linear_color("8c9a3a"), rng.random())

    @staticmethod
    def vary_ellipses(ellipses, rng):
        return [
            (cx + rng.uniform(-0.08, 0.08), cy + rng.uniform(-0.08, 0.08),
             rx * rng.uniform(0.90, 1.12), ry * rng.uniform(0.90, 1.12),
             rng.uniform(-0.44, 0.44))
            for cx, cy, rx, ry in ellipses
        ]

    @staticmethod
    def ellipse(u, v, shape):
        cx, cy, rx, ry, angle = shape
        c, s = np.cos(angle), np.sin(angle)
        dx, dy = u - cx, v - cy
        return 1 - np.hypot((c * dx + s * dy) / rx, (c * dy - s * dx) / ry)

    def outline(self, x, y):
        u, v = 2 * x / self.preset.width, 2 * y / self.preset.depth
        s = self.seed
        a = u + 0.26 * (noise(u, v, 2.1, s + 11) - 0.5)
        b = v + 0.29 * (noise(u, v, 2.4, s + 19) - 0.5)
        lobes = np.maximum.reduce([self.ellipse(a, b, shape) for shape in self.lobes])
        lobe_warp = 0.24 * (noise(u, v, 5.1, s + 31) - 0.5)
        fray = 0.16 * (noise(u, v, 18.1, s + 47) - 0.5)
        body = lobes + lobe_warp
        for shape in self.gaps:
            body = np.minimum(body, -0.58 * self.ellipse(a, b, shape) + 1.3 * lobe_warp)
        return body, body + fray

    def fields(self, x, y, body, margin):
        """Return mat height, fine clumping, growth, and color in metre space."""
        s = self.seed
        edge = ease(margin / 0.105)
        broad = noise(x, y, 11.6, s + 101)
        hummocks = noise(x, y, 29, s + 103)
        # Warp the millimetre-scale field to break up its sampling directions.
        u = 0.82 * x - 0.57 * y + 0.016 * (noise(x, y, 37, s + 107) - 0.5)
        v = 0.57 * x + 0.82 * y + 0.016 * (noise(x, y, 39, s + 109) - 0.5)
        buds = noise(u, v, 113, s + 113)
        grain = noise(u, v, 281, s + 127)
        vigor = 0.56 * noise(x, y, 13.2, s + 131) + 0.26 * hummocks + 0.18 * buds
        mounds = self.preset.relief * (0.19 + 0.98 * broad**1.65 + 0.35 * hummocks**1.3)
        height = edge * (ease(body / 0.64) * mounds + 0.0068 * buds**1.9 + 0.0031 * grain)
        moss = blend(linear_color("233519"), self.growth_color, ease(0.92 * vigor + 0.23 * grain - 0.06))
        felt = blend(linear_color("38301d"), moss, 0.31 + 0.43 * grain)
        mat = blend(felt, moss, 0.20 + 0.80 * ease(body / 0.28))
        return height, buds, vigor, mat


def mat_geometry(patch):
    """Clip the sampled mat at its growth boundary, including the edges of gaps."""
    pitch = 0.0019
    axes = [
        np.linspace(-0.74 * size, 0.74 * size, int(np.ceil(1.48 * size / pitch)) + 1)
        for size in (patch.preset.width, patch.preset.depth)
    ]
    x, y = np.meshgrid(*axes)
    xy = np.column_stack((x.ravel(), y.ravel()))
    _, margin = patch.outline(*xy.T)
    grid = np.arange(x.size, dtype=np.int32).reshape(x.shape)
    a, b = grid[:-1, :-1], grid[:-1, 1:]
    c, d = grid[1:, :-1], grid[1:, 1:]
    faces = np.stack((a, b, d, a, d, c), axis=-1).reshape(-1, 3)
    inside = margin[faces] > 0
    count = inside.sum(axis=1)
    complete = faces[count == 3]
    partially_inside = faces[(count == 1) | (count == 2)]
    # With one inner corner start there; with two start at the outer corner.
    partial_count = count[(count == 1) | (count == 2)]
    first = np.argmax((margin[partially_inside] > 0) == (partial_count == 1)[:, None], axis=1)
    a, b, c = np.take_along_axis(partially_inside, (first[:, None] + np.arange(3)) % 3, axis=1).T
    crossings = np.column_stack((a, b, a, c)).reshape(-1, 2)
    edges, inverse = np.unique(np.sort(crossings, axis=1), axis=0, return_inverse=True)
    start, end = edges.T
    factor = margin[start] / (margin[start] - margin[end])
    boundary = blend(xy[start], xy[end], factor)
    near_b, near_c = (len(xy) + inverse.reshape(-1, 2)).T
    one, two = partial_count == 1, partial_count == 2
    faces = np.concatenate((
        complete,
        np.column_stack((a, near_b, near_c))[one],
        np.column_stack((near_b, b, c))[two],
        np.column_stack((near_b, c, near_c))[two],
    ))
    vertices, remap = np.unique(faces, return_inverse=True)
    xy = np.concatenate((xy, boundary))[vertices]
    margins = np.concatenate((margin, np.zeros(len(boundary))))[vertices]
    body, _ = patch.outline(*xy.T)
    height, _, _, color = patch.fields(*xy.T, body, margins)
    position = np.column_stack((xy, height))
    return position, remap.reshape(-1, 3), color


def shoot_geometry(patch, density, rng):
    """Scatter low, folded phyllids whose overlapping tips texture the mat."""
    pitch = 0.0038 / np.sqrt(density)
    x, y = np.meshgrid(
        np.arange(-0.74 * patch.preset.width, 0.74 * patch.preset.width, pitch),
        np.arange(-0.74 * patch.preset.depth, 0.74 * patch.preset.depth, pitch),
    )
    x = x.ravel() + rng.uniform(-0.49, 0.49, x.size) * pitch
    y = y.ravel() + rng.uniform(-0.49, 0.49, y.size) * pitch
    body, margin = patch.outline(x, y)
    height, buds, vigor, mat = patch.fields(x, y, body, margin)
    edge = ease(margin / 0.15)
    chance = patch.preset.density * (0.31 + 0.42 * vigor + 0.73 * buds) * (0.62 + 0.38 * edge)
    keep = (margin > 0.011) & (rng.random(x.size) < chance)
    x, y, z, edge, vigor, mat = (values[keep] for values in (x, y, height, edge, vigor, mat))
    # Align shoots to the local mat on hummocks and wherever the rim slopes down.
    h = 0.0016
    east = patch.fields(x + h, y, *patch.outline(x + h, y))[0]
    west = patch.fields(x - h, y, *patch.outline(x - h, y))[0]
    north = patch.fields(x, y + h, *patch.outline(x, y + h))[0]
    south = patch.fields(x, y - h, *patch.outline(x, y - h))[0]
    dx, dy = np.clip(np.stack((east - west, north - south)) / (2 * h), -1.2, 1.2)
    up = np.column_stack((-dx, -dy, np.ones_like(dx)))
    right = np.column_stack((np.ones_like(dx), np.zeros_like(dx), dx))
    up /= np.linalg.norm(up, axis=1, keepdims=True)
    right /= np.linalg.norm(right, axis=1, keepdims=True)
    forward = np.cross(up, right)
    count = len(x)
    shape = (count, 1)
    leaf_shape = (count, 6)
    level = np.linspace(0.22, 0.92, 6)
    phase = rng.uniform(0, 2 * np.pi, shape)
    angle = phase + 2.40 * np.arange(6) + rng.uniform(-0.35, 0.35, leaf_shape)
    outward = np.stack((np.cos(angle), np.sin(angle), np.zeros(leaf_shape)), axis=-1)
    across = np.stack((-np.sin(angle), np.cos(angle), np.zeros(leaf_shape)), axis=-1)
    upright = np.clip(patch.preset.upright + rng.uniform(-0.28, 0.28, shape), 0, 1)
    size = rng.uniform(0.69, 1.27, shape) * (0.63 + 0.37 * edge[:, None])
    height = (0.0019 + 0.0040 * upright) * size
    lean = (0.0010 + 0.0048 * (1 - upright)) * size
    dx, dy = lean * np.cos(phase), lean * np.sin(phase)
    center = np.stack((dx * level**1.6, dy * level**1.6, height * level), axis=-1)
    length = rng.uniform(0.0023, 0.0045, leaf_shape) * size * (1.19 - 0.36 * level)
    width = rng.uniform(0.19, 0.31, leaf_shape) * length
    rise = length * (0.04 + 0.27 * upright + 0.31 * level)
    bend = length * rng.uniform(0.10, 0.23, leaf_shape)
    mid = center + outward * (0.45 * length[..., None])
    mid[..., 2] += 0.55 * rise + bend
    shoulder = center + outward * (0.77 * length[..., None])
    shoulder[..., 2] += 0.92 * rise + 0.57 * bend
    tip = center + outward * length[..., None] + across * (0.18 * width[..., None])
    tip[..., 2] += rise
    ridge = (0, 0, 1)
    vertices = np.stack((
        center, mid - across * width[..., None], mid + ridge * (0.43 * width[..., None]),
        mid + across * (0.93 * width[..., None]),
        shoulder - across * (0.48 * width[..., None]), shoulder + ridge * (0.31 * width[..., None]),
        shoulder + across * (0.43 * width[..., None]), tip,
    ), axis=2)
    basis = np.stack((right, forward, up), axis=1)
    vertices = np.einsum("nlvi,nij->nlvj", vertices, basis)
    vertices += np.column_stack((x, y, np.maximum(0, z - 0.0009)))[:, None, None, :]
    vertices[..., 2] = np.maximum(0, vertices[..., 2])
    triangles = np.array(((0, 1, 2), (0, 2, 3), (1, 4, 5), (1, 5, 2), (2, 5, 6),
                          (2, 6, 3), (4, 7, 5), (5, 7, 6)), dtype=np.int32)
    offsets = np.arange(6 * count, dtype=np.int32) * vertices.shape[2]
    faces = triangles[None, :, :] + offsets[:, None, None]
    tip_tone = ease(0.12 + 0.88 * vigor[:, None] + rng.uniform(-0.21, 0.19, leaf_shape))
    crown = blend(linear_color("40592a"), patch.growth_color, tip_tone)
    crown *= rng.uniform(0.69, 1.25, leaf_shape)[..., None]
    color = blend(mat[:, None, None, :], crown[:, :, None, :],
                  np.array((0.05, 0.49, 0.59, 0.50, 0.76, 0.82, 0.73, 0.94))[None, None, :])
    return vertices.reshape(-1, 3), faces.reshape(-1, 3), color.reshape(-1, 3)


def felt_normal_texture():
    """Make a periodic tangent-space normal map for the finest mat fibres."""
    n = 256
    rng = np.random.default_rng(349)
    spectrum = np.fft.rfft2(rng.standard_normal((n, n)))
    frequency = n * np.hypot(np.fft.rfftfreq(n)[None, :], np.fft.fftfreq(n)[:, None])
    height = np.zeros((n, n))
    for band, width, relief in ((16, 7, 0.00047), (43, 14, 0.00017)):
        bandpass = np.exp(-0.5 * ((frequency - band) / width)**2)
        field = np.fft.irfft2(spectrum * bandpass)
        height += relief * ease(0.46 + 0.23 * field / field.std())
    pitch = FELT_TILE_METRES / n
    dx = (np.roll(height, -1, axis=1) - np.roll(height, 1, axis=1)) / (2 * pitch)
    dy = (np.roll(height, -1, axis=0) - np.roll(height, 1, axis=0)) / (2 * pitch)
    normals = np.stack((-dx, -dy, np.ones_like(dx)), axis=2)
    normals /= np.linalg.norm(normals, axis=2, keepdims=True)
    pixels = np.ones((n, n, 4), dtype=np.float32)
    pixels[:, :, :3] = 0.5 + 0.5 * normals
    image = bpy.data.images.new("Moss felt normal", width=n, height=n, alpha=False)
    image.colorspace_settings.name = "Non-Color"
    image.pixels.foreach_set(pixels.ravel())
    image.pack()
    return image


def moss_material(name, roughness, normal_texture=None, two_sided=False):
    material = bpy.data.materials.new(name)
    material.diffuse_color = (*linear_color("5e7638"), 1)
    material.use_backface_culling = not two_sided
    if material.node_tree is None:
        material.use_nodes = True
    nodes = material.node_tree.nodes
    pigment = nodes.new("ShaderNodeVertexColor")
    pigment.layer_name = "Moss pigment"
    shader = nodes.get("Principled BSDF")
    shader.inputs["Roughness"].default_value = roughness
    material.node_tree.links.new(pigment.outputs["Color"], shader.inputs["Base Color"])
    if normal_texture:
        texture = nodes.new("ShaderNodeTexImage")
        texture.image = normal_texture
        normal_map = nodes.new("ShaderNodeNormalMap")
        material.node_tree.links.new(texture.outputs["Color"], normal_map.inputs["Color"])
        material.node_tree.links.new(normal_map.outputs["Normal"], shader.inputs["Normal"])
    return material


def mesh_object(name, geometry, material, scale, felt_uv=False):
    position, faces, color = geometry
    mesh = bpy.data.meshes.new(name)
    mesh.vertices.add(len(position))
    mesh.loops.add(3 * len(faces))
    mesh.polygons.add(len(faces))
    mesh.vertices.foreach_set("co", np.asarray(position * scale, dtype=np.float32).ravel())
    mesh.polygons.foreach_set("loop_start", np.arange(0, 3 * len(faces), 3, dtype=np.int32))
    mesh.polygons.foreach_set("vertices", np.asarray(faces, dtype=np.int32).ravel())
    mesh.update(calc_edges=True)
    mesh.polygons.foreach_set("use_smooth", np.ones(len(faces), dtype=np.bool_))
    mesh.materials.append(material)
    pigment = mesh.color_attributes.new(name="Moss pigment", type="FLOAT_COLOR", domain="POINT")
    rgba = np.ones((len(position), 4), dtype=np.float32)
    rgba[:, :3] = color
    pigment.data.foreach_set("color", rgba.ravel())
    mesh.color_attributes.active_color = pigment
    if felt_uv:
        uv = mesh.uv_layers.new(name="Felt")
        coords = position[faces.ravel(), :2] / FELT_TILE_METRES
        uv.uv.foreach_set("vector", np.asarray(coords, dtype=np.float32).ravel())
    obj = bpy.data.objects.new(name, mesh)
    bpy.context.collection.objects.link(obj)
    return obj


def build_patch(name, seed, density, scale, materials):
    patch_seed = np.random.SeedSequence([seed, list(PRESETS).index(name)]).generate_state(1)[0].item()
    patch = Patch(PRESETS[name], patch_seed)
    label = f"Moss {name} {seed}"
    objects = (
        mesh_object(f"{label} mat", mat_geometry(patch), materials[0], scale, felt_uv=True),
        mesh_object(f"{label} foliage", shoot_geometry(patch, density, np.random.default_rng(patch_seed + 1)),
                    materials[1], scale),
    )
    root = bpy.data.objects.new(label, None)
    bpy.context.collection.objects.link(root)
    root["preset"], root["seed"] = name, str(seed)
    for obj in objects:
        obj.parent = root
    return root, objects


def export_patch(path, root, objects):
    bpy.ops.object.select_all(action="DESELECT")
    for obj in (root, *objects):
        obj.select_set(True)
    result = bpy.ops.export_scene.gltf(
        filepath=str(path), export_format="GLB", use_selection=True, export_animations=False,
        export_extras=True, export_vertex_color="ACTIVE",
    )
    if "FINISHED" not in result:
        raise RuntimeError(f"Could not export {path}")
    print(f"{path.name}: {sum(len(obj.data.polygons) for obj in objects):,} triangles", flush=True)


def aim(obj, point):
    obj.rotation_euler = (Vector(point) - obj.location).to_track_quat("-Z", "Y").to_euler()


def preview(path, roots, view, scale, samples):
    scene = bpy.context.scene
    scene.render.engine = "CYCLES"
    scene.cycles.samples = samples
    scene.cycles.use_denoising = True
    scene.view_settings.view_transform = "AgX"
    if scene.world.node_tree is None:
        scene.world.use_nodes = True
    background = scene.world.node_tree.nodes.get("Background")
    background.inputs["Color"].default_value = (0.115, 0.137, 0.104, 1)
    background.inputs["Strength"].default_value = 0.34
    targets = len(roots)
    if view == "close":
        focus, eye = (0, 0, 0.010), (0.26, -0.47, 0.30)
        ortho, resolution = 0.32, (1440, 1024)
    else:
        columns = min(3, targets)
        rows = (targets + columns - 1) // columns
        for index, root in enumerate(roots):
            column, row = index % columns, index // columns
            row_length = min(columns, targets - row * columns)
            root.location.x = (column - (row_length - 1) / 2) * 0.70 * scale
            root.location.y = ((rows - 1) / 2 - row) * 0.60 * scale
        focus, eye = (0, 0, 0.01), (0.10, -1.60, 2.30)
        ortho, resolution = columns * 0.69, (columns * 680, rows * 480)

    camera = bpy.data.objects.new("Moss preview camera", bpy.data.cameras.new("Moss preview camera"))
    scene.collection.objects.link(camera)
    camera.location = Vector(eye) * scale
    camera.data.type = "ORTHO"
    camera.data.ortho_scale = ortho * scale
    aim(camera, Vector(focus) * scale)
    scene.camera = camera
    for name, location, energy, size, color in (
        ("Canopy light", (-0.69, -0.37, 0.63), 36, 0.58, (1.0, 0.93, 0.79)),
        ("Sky fill", (0.82, 0.31, 0.76), 12, 0.92, (0.77, 0.86, 1.0)),
        ("Rim light", (-0.33, 0.85, 0.47), 16, 0.51, (0.94, 1.0, 0.79)),
    ):
        data = bpy.data.lights.new(name, "AREA")
        data.energy, data.size, data.color = energy * scale**2, size * scale, color
        light = bpy.data.objects.new(name, data)
        scene.collection.objects.link(light)
        light.location = Vector(location) * scale
        aim(light, (0, 0, 0))
    scene.render.film_transparent = True
    scene.render.image_settings.file_format = "PNG"
    scene.render.resolution_x, scene.render.resolution_y = resolution
    scene.render.resolution_percentage = 100
    scene.render.filepath = str(path)
    bpy.ops.render.render(write_still=True)


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--preset", choices=("all", *PRESETS), default="all")
    parser.add_argument("--seed", type=int, default=DEFAULT_SEED)
    parser.add_argument("--variants", type=int, default=1, help="consecutive seeds per preset")
    parser.add_argument("--density", type=float, default=1.0, help="shoot count multiplier")
    parser.add_argument("--scale", type=float, default=1.0, help="uniform physical scale multiplier")
    parser.add_argument("--output", type=Path, default=OUTPUT)
    parser.add_argument("--preview", choices=("gallery", "close"), help="also render a transparent PNG")
    parser.add_argument("--samples", type=int, default=32, help="Cycles samples per preview pixel")
    args = parser.parse_args(argv)
    if args.seed < 0 or args.variants < 1:
        parser.error("--seed must be nonnegative and --variants must be positive")
    if not 0.25 <= args.density <= 2.5 or not 0.2 <= args.scale <= 3:
        parser.error("--density must be in [0.25, 2.5] and --scale in [0.2, 3]")
    if args.samples < 1:
        parser.error("--samples must be positive")

    bpy.ops.wm.read_factory_settings(use_empty=True)
    scene = bpy.context.scene
    scene.world = bpy.data.worlds.new("Moss preview world")
    scene.unit_settings.system = "METRIC"
    args.output.mkdir(parents=True, exist_ok=True)
    materials = (
        moss_material("Moss mat", 0.88, normal_texture=felt_normal_texture()),
        moss_material("Moss foliage", 0.76, two_sided=True),
    )
    names = PRESETS if args.preset == "all" else (args.preset,)
    preview_roots = []
    for name in names:
        for seed in range(args.seed, args.seed + args.variants):
            root, objects = build_patch(name, seed, args.density, args.scale, materials)
            export_patch(args.output / f"moss_{name}_{seed:04d}.glb", root, objects)
            # One representative seed per preset in the gallery, one patch in the close-up.
            if args.preview and seed == args.seed and (args.preview == "gallery" or not preview_roots):
                preview_roots.append(root)
            else:
                for obj in objects:
                    mesh = obj.data
                    bpy.data.objects.remove(obj, do_unlink=True)
                    bpy.data.meshes.remove(mesh)
                bpy.data.objects.remove(root, do_unlink=True)
    if args.preview:
        preview(args.output / f"moss_{args.preview}.png", preview_roots, args.preview, args.scale, args.samples)


if __name__ == "__main__":
    main(sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else [])
