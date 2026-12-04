"""Compile a continuous five-metre moss surface inside Blender 5.3."""

import argparse
from dataclasses import asdict, dataclass
import json
from math import cos, sin, tau
from pathlib import Path
from random import Random
import struct
import sys
from time import perf_counter

import bpy
import numpy as np
from mathutils import Vector

if __name__ == "__main__":
    sys.path.insert(0, str(Path(__file__).resolve().parent))

import colibri_moss_description as recipe
import colibri_surface_compiler as core

DEFAULT_OUTPUT = Path("target/colibri-moss-surface")
ATLAS = 4096
GROUND_CELL = 1728
DETAIL_CELL = 192
GUTTER = 12
BED_GRID = (224, 112, 56)
SURFACE_NAME = "Colibri Moss"
PALETTE = ("537025", "5a7431", "77943a", "426431", "8b9b42", "527b2b")
LOD_SHOOT_RETENTION = (1.0, 0.25, 0.0)


def scene_name(profile):
    return f"{SURFACE_NAME} {profile:02d}%"


def lod_name(profile, lod):
    return f"Moss {profile:02d} LOD {lod}"


def terrain_cell(profile):
    i = recipe.PROFILES.index(profile)
    return ((i % 2) * GROUND_CELL, (i // 2) * GROUND_CELL, GROUND_CELL)


def detail_cell(i):
    return (GROUND_CELL * 2 + i % 3 * DETAIL_CELL, i // 3 * DETAIL_CELL, DETAIL_CELL)


def felt_cell():
    return (0, GROUND_CELL * 2, ATLAS - GROUND_CELL * 2)


def uv_in(cell, uv):
    x, y, width = cell
    return (np.asarray(uv, dtype=np.float32) * (width - 2 * GUTTER - 1) +
            np.asarray([x + GUTTER + 0.5, y + GUTTER + 0.5], dtype=np.float32)) / ATLAS


def color(code):
    return core.rgb(code).astype(np.float32)


def facet_distance(x, y, frequency, seed):
    """Distance to jittered points for irregular clods and moss canopy texture."""
    x = x * frequency
    y = y * frequency
    i, j = np.floor(x).astype(np.int32), np.floor(y).astype(np.int32)
    u, v = (x - i).astype(np.float32), (y - j).astype(np.float32)
    closest = np.full(x.shape, 4, dtype=np.float32)
    for dx, dy in ((-1, -1), (-1, 0), (-1, 1), (0, -1), (0, 0), (0, 1), (1, -1), (1, 0), (1, 1)):
        sx = dx + (0.13 + 0.74 * recipe.grid_hash(i + dx, j + dy, seed)) - u
        sy = dy + (0.13 + 0.74 * recipe.grid_hash(i + dx, j + dy, seed + 5)) - v
        np.minimum(closest, sx * sx + sy * sy, out=closest)
    return np.sqrt(closest)


def quantize_maps(base, ao, roughness, height, pitch):
    dh_y, dh_x = np.gradient(height / pitch)
    normal = np.stack((-dh_x, -dh_y, np.ones_like(height)), axis=-1)
    normal /= np.linalg.norm(normal, axis=-1, keepdims=True)
    orm = np.stack((ao, roughness, np.zeros_like(ao)), axis=-1)
    return tuple(np.rint(recipe.saturate(pixels) * 255).astype(np.uint8)
                 for pixels in (base, orm, normal * 0.5 + 0.5))


def substrate_textures(description, size):
    """Synthesize the whole terrain atlas cell directly in world coordinates."""
    field = description.field
    seed = field.seed
    axis = np.linspace(-recipe.SIZE * 0.5, recipe.SIZE * 0.5, size, dtype=np.float32)
    x, y = np.meshgrid(axis, axis)
    moss = field.coverage(x, y)
    damp = recipe.noise(x, y, 3.4, seed + 491)
    mottling = recipe.noise(x, y, 13.5, seed + 671)
    fine = recipe.noise(x, y, 73.1, seed + 713)
    grain = recipe.noise(x, y, 231.7, seed + 719)
    humus = facet_distance(x + 0.019 * mottling, y, 117, seed + 731)
    shoots = facet_distance(x + (fine - 0.5) * 0.012, y, 89.0, seed + 733)
    clod = np.exp(-5.0 * humus * humus)
    bunch = np.exp(-4.2 * shoots * shoots)
    mottled_moss = recipe.saturate(0.21 + 0.49 * damp + 0.27 * mottling + 0.15 * fine)
    dark_soil = color("1c1b15")
    light_soil = color("6b5136")
    soil_value = recipe.saturate(0.10 + 0.25 * mottling + 0.17 * fine + 0.24 * grain + 0.25 * clod - 0.21 * damp)
    soil_color = dark_soil + (light_soil - dark_soil) * soil_value[..., None]
    green_dark = color("192915")
    green_tip = color("63792f")
    green_value = recipe.saturate(0.34 * mottled_moss + 0.22 * fine + 0.33 * bunch + 0.13 * grain)
    green = green_dark + (green_tip - green_dark) * green_value[..., None]
    dead = recipe.ease((mottling - 0.70) * 4.1) * (1 - 0.58 * damp)
    green += dead[..., None] * (color("292315") - green * 0.15)
    moisture = recipe.ease((damp - 0.58) * 2.3)
    base = soil_color * (1 - moss[..., None]) + green * moss[..., None]
    base *= (1 - 0.22 * moisture[..., None])

    # The low-frequency height stays in the bed mesh. Millimetre-scale relief
    # supplies the normal atlas and an ambient-only microcavity estimate.
    soil_relief = 0.0015 * clod + 0.0016 * grain + 0.0017 * fine
    moss_relief = 0.0040 * bunch + 0.0024 * fine + 0.0012 * grain
    height = soil_relief * (1 - moss) + moss_relief * moss
    ao = recipe.saturate(0.62 + 0.30 * (0.28 * grain + 0.72 * ((1 - moss) * clod + moss * bunch)))
    rough = recipe.saturate(0.83 - 0.17 * moss - 0.13 * moisture + 0.07 * grain)
    return quantize_maps(base, ao, rough, height, recipe.SIZE / (size - 1))


def leaf_textures(index, size, seed):
    u, v = np.meshgrid(np.linspace(0, 1, size, dtype=np.float32), np.linspace(0, 1, size, dtype=np.float32))
    fleck = recipe.noise(u, v, 15, seed + index * 83)
    pores = recipe.noise(u, v, 51, seed + index * 29)
    vein = np.exp(-np.abs(u - 0.5) * (30 + 54 * v))
    fresh = color(PALETTE[index])
    base = fresh * (0.64 + 0.19 * fleck + 0.15 * pores + 0.20 * vein)[..., None]
    base += (1 - v)[..., None] ** 3 * (color("5b5129") - fresh) * 0.46
    ao = 0.78 + 0.15 * fleck
    rough = 0.48 + 0.20 * pores
    return quantize_maps(base, ao, rough, 0.00006 * fleck + 0.000075 * vein, 0.009 / size)


def felt_textures(size, seed):
    """Synthesize periodic millimetre-scale leaflets, fibres and clods."""
    rng = np.random.default_rng((seed + 613) & 0xFFFFFFFF)
    fibres = np.zeros((size, size), dtype=np.float32)
    pigment = np.zeros_like(fibres)
    for _ in range(4910):
        x, y = rng.integers(0, size, size=2)
        angle = rng.uniform(0, tau)
        length = rng.uniform(1.7, 7.5)
        width = rng.uniform(0.65, 1.95)
        half = int(length) + 1
        axis = np.arange(-half, half + 1)
        di, dj = np.meshgrid(axis, axis)
        u = (di * cos(angle) + dj * sin(angle)) / length
        v = (dj * cos(angle) - di * sin(angle)) / width
        shape = np.maximum(0, 1 - np.abs(u)**1.37 - (v + 0.18*u*u)**2)
        xx, yy = np.ix_((y + axis) % size, (x + axis) % size)
        fibres[xx, yy] = np.maximum(fibres[xx, yy], shape * rng.uniform(0.32, 0.95))
        pigment[xx, yy] = np.maximum(pigment[xx, yy], shape * rng.uniform(0.13, 0.64))
    grain = rng.random((size, size), dtype=np.float32)
    grains = (grain + np.roll(grain, 1, axis=0) + np.roll(grain, 1, axis=1)) / 3
    c = 0.37 + 0.29 * pigment + 0.15 * fibres + 0.17 * grains
    base = np.stack((c * 1.04, c, c * 0.86), axis=-1)
    ao = 0.47 + 0.42 * fibres + 0.09 * grains
    rough = 0.80 + 0.11 * grains
    height = 0.00072 * fibres + 0.00022 * grains
    tile = np.pad(height, 1, mode="wrap")
    d_y, d_x = np.gradient(tile / (recipe.SIZE / 16 / size))
    d_y, d_x = d_y[1:-1, 1:-1], d_x[1:-1, 1:-1]
    normal = np.stack((-d_x, -d_y, np.ones_like(height)), axis=-1)
    normal /= np.linalg.norm(normal, axis=-1, keepdims=True)
    orm = np.stack((ao, rough, np.zeros_like(ao)), axis=-1)
    for pixels in (base, orm, normal):
        pixels[-1] = pixels[0]
        pixels[:, -1] = pixels[:, 0]
    return tuple(np.rint(recipe.saturate(pixels) * 255).astype(np.uint8)
                 for pixels in (base, orm, normal * 0.5 + 0.5))


def atlas_textures(descriptions, output, seed):
    """Write three shared PBR atlases with mip gutters for the ground and detail cells."""
    images = [np.zeros((ATLAS, ATLAS, 3), dtype=np.uint8) for _ in range(3)]
    images[1][:] = (255, 215, 0)
    images[2][:] = (128, 128, 255)

    def paste(cell, textures):
        x, y, size = cell
        for canvas, pixels in zip(images, textures, strict=True):
            canvas[y:y+size, x:x+size] = np.pad(
                pixels, ((GUTTER, GUTTER), (GUTTER, GUTTER), (0, 0)), mode="edge")

    for desc in descriptions:
        cell = terrain_cell(desc.profile)
        paste(cell, substrate_textures(desc, cell[2] - 2 * GUTTER))
    cell = felt_cell()
    paste(cell, felt_textures(cell[2] - 2 * GUTTER, seed))
    size = DETAIL_CELL - 2 * GUTTER
    for p in range(len(PALETTE)):
        paste(detail_cell(p), leaf_textures(p, size, seed))
    offsets = (6, 16, 26, 32)
    for family, count, offset in zip(recipe.KINDS, recipe.VARIANT_COUNTS, offsets, strict=True):
        kind = {"leaf": "Leaf", "fragment": "Leaf", "twig": "Twig", "stone": "Stone"}[family]
        for k in range(count):
            values = core.texture_cell(kind, k, size, (seed + offset * 1151 + k * 91) & 0xFFFFFFFF)
            base, orm, normal = values
            if family in {"leaf", "fragment"}:
                bark = color("59412c") if family == "fragment" else color("805737")
                mix = 0.52 if family == "fragment" else 0.22
                base = base * (1 - mix) + bark * mix
                u, v = np.meshgrid(np.linspace(0, 1, size, dtype=np.float32), np.linspace(0, 1, size, dtype=np.float32))
                speckle = core.value_noise(u, v, 57, (seed + 993 + k * 63) & 0xFFFFFFFF)
                base *= (1 - 0.39 * recipe.ease((speckle - 0.53) * 2.4))[..., None]
                base *= 0.76 if family == "fragment" else 0.92
            paste(detail_cell(offset + k), [np.rint(recipe.saturate(pixels) * 255).astype(np.uint8)
                                           for pixels in (base, orm, normal)])
    paths = [output / f"moss_{name}.png" for name in ("base_color", "orm", "normal")]
    for path, pixels in zip(paths, images, strict=True):
        core.write_png(path, pixels)
    return paths


@dataclass
class MeshData:
    """Array layout used by the Blender and GLB mesh stages."""

    position: np.ndarray
    faces: np.ndarray
    uv: np.ndarray
    color: np.ndarray
    ao: np.ndarray


def mesh_arrays(positions, faces, uv, tint, ao):
    return MeshData(np.asarray(positions, dtype=np.float32), np.asarray(faces, dtype=np.int32),
                    np.asarray(uv, dtype=np.float32), np.asarray(tint, dtype=np.float32),
                    np.asarray(ao, dtype=np.float32))


def bed_tint(field, x, y):
    """Put continuous pigment on the vertices beneath the tiled macro detail."""
    wet = recipe.noise(x, y, 3.4, field.seed + 491)
    grain = recipe.noise(x, y, 13.5, field.seed + 671)
    t = recipe.saturate(0.40 + 0.28 * grain + 0.43 * wet)
    moss = color("273712") + t[..., None] * (color("63752e") - color("273712"))
    soil = color("251f18") + grain[..., None] * (color("624a30") - color("251f18"))
    cover = field.coverage(x, y)[..., None]
    base = soil * (1 - cover) + moss * cover
    nominal_tile = np.array([0.60, 0.58, 0.50], dtype=np.float32)
    linear_base = ((base + 0.055) / 1.055)**2.4
    return (linear_base / (((nominal_tile + 0.055) / 1.055)**2.4)).reshape(-1, 3)


def bed_grid(description, lod):
    n = BED_GRID[lod]
    field = description.field
    axis = np.linspace(-recipe.SIZE * 0.5, recipe.SIZE * 0.5, n + 1, dtype=np.float32)
    x, y = np.meshgrid(axis, axis)
    z = field.height(x, y)
    u = x / recipe.SIZE + 0.5
    v = y / recipe.SIZE + 0.5
    index = np.arange((n + 1)**2, dtype=np.int32).reshape(x.shape)
    a, b, c, d = (values.ravel() for values in (index[:-1, :-1], index[:-1, 1:],
                                                 index[1:, :-1], index[1:, 1:]))
    faces = np.stack((np.column_stack((a, b, d)), np.column_stack((a, d, c))), axis=1).reshape(-1, 3)
    canopy = field.coverage(x, y)
    ao = (1 - canopy * (0.16 + 0.22 * recipe.noise(x, y, 16.3, field.seed + 893))).ravel()
    uv = np.stack((u, v), axis=-1).reshape(-1, 2)
    if lod == 0:
        # UV islands share the original edge vertices. The microtexture is
        # periodic, and the pigment and height fields stay continuous.
        tiled = uv[faces] * 16
        origin = np.floor(tiled.mean(axis=1, keepdims=True))
        uv = uv_in(felt_cell(), np.clip(tiled - origin, 0, 1))
        tint = bed_tint(field, x, y)
    else:
        uv = uv_in(terrain_cell(description.profile), uv)
        tint = np.ones((x.size, 3), dtype=np.float32)
    return mesh_arrays(np.stack((x, y, z), axis=-1).reshape(-1, 3), faces, uv, tint, ao)


def bed_sample(mesh, lod, x, y):
    """Find the exact triangle height used by this mesh LOD under a placement."""
    count = BED_GRID[lod]
    ix = np.clip((x / recipe.SIZE + 0.5) * count, 0, count - 1e-4)
    iy = np.clip((y / recipe.SIZE + 0.5) * count, 0, count - 1e-4)
    j, k = ix.astype(np.int32), iy.astype(np.int32)
    u, v = ix - j, iy - k
    height = mesh.position[:, 2].reshape(count+1, count+1)
    a, b, c, d = height[k, j], height[k, j+1], height[k+1, j], height[k+1, j+1]
    return a + np.where(u >= v, u * (b-a) + v * (d-b), v * (c-a) + u * (d-c))


def shoot_template(spec, lod):
    """Tessellate foliage with a spreading crown and a layered central shoot."""
    g = core.Geometry()

    def axis(t):
        curve = spec.lean * t**1.65
        return np.array([curve, -0.25 * curve * t, spec.height * (1.17 * t - 0.17 * t * t)])

    def add(pos, uv, tone):
        return g.vertex(pos, uv, (tone, tone, tone))

    def leaf(p, end, across, width, tone, ribbed):
        middle = p * 0.55 + end * 0.45 + (0, 0, width * 0.53)
        root = add(p, (0.50, 0), tone * 0.63)
        left = add(middle - across * width, (0.02, 0.44), tone * 0.81)
        right = add(middle + across * width * 0.86, (0.98, 0.47), tone * 0.85)
        tip = add(end, (0.59, 1), min(1.0, tone * 1.15))
        if ribbed:
            ridge = add(middle + (0, 0, width * 0.51), (0.53, 0.45), tone)
            g.faces.extend(((root, ridge, left), (ridge, tip, left),
                            (root, right, ridge), (ridge, right, tip)))
        else:
            g.faces.extend(((root, right, left), (left, right, tip)))

    spreading = spec.habit == "creeping"
    count = (4 if spreading else spec.basal_leaves) if lod == 0 else 3
    for i in range(count):
        t = i / count
        angle = i * spec.azimuth_step + 0.72 * sin(i * 2.4)
        p = np.array((0.0014 * cos(angle), 0.0014 * sin(angle), 0.0029 + 0.0034 * t))
        s = 0.71 + 0.39 * (0.5 + 0.5 * sin(i * 4.77 + spec.lean * 100))
        length = spec.basal_span * s * (1 if spreading else 0.73)
        end = p + (cos(angle) * length, sin(angle) * length, 0.0031 + 0.0029 * sin(i * 2.3))
        across = np.array((sin(angle), -cos(angle), 0))
        if spreading and lod == 0:
            forward = np.array((cos(angle), sin(angle), 0))
            for step in range(6):
                q = (step + 1) / 7
                center = p * (1 - q) + end * q + (0, 0, 0.0019 * sin(q * tau * 0.5))
                direction = 1 if step % 2 == 0 else -1
                wing = (spec.leaf_width * 3.9) * (0.91 - 0.52 * q)
                tip = center + forward * (wing * 0.62) + across * (wing * direction) + (0, 0, 0.0011)
                leaf(center, tip, forward * direction, wing * 0.33, 0.76 + 0.18 * q, False)
            leaf(p, end, across, spec.leaf_width * 0.60, 0.79, False)
        else:
            width = spec.leaf_width * (1.27 + 0.56 * s)
            leaf(p, end, across, width, 0.70 + 0.22 * s, lod == 0)

    if lod == 0 and not spreading:
        rings = []
        for t, width in ((0.0, 0.00040), (0.50, 0.00030), (0.90, 0.00019)):
            p = axis(t)
            ring = [add(p + (cos(a)*width, sin(a)*width, 0), (0.5 + cos(a)*0.20, t), 0.43 + 0.41*t)
                    for a in (0, tau/3, tau*2/3)]
            rings.append(ring + ring[:1])
        for low, high in zip(rings, rings[1:]):
            for a, b, c, d in zip(low, low[1:], high, high[1:]):
                g.faces.extend(((a, b, d), (a, d, c)))
        tip = add(axis(1.0), (0.5, 1), 0.88)
        g.faces.extend((a, b, tip) for a, b in zip(rings[-1], rings[-1][1:]))

    leaf_count = (spec.leaves if lod == 0 else 2) if not spreading else 0
    for i in range(leaf_count):
        t = 0.17 + 0.79 * i / max(1, leaf_count - 1)
        angle = i * spec.azimuth_step + 0.17 * t
        p = axis(t)
        side = np.array([cos(angle), sin(angle), 0])
        across = np.array([sin(angle), -cos(angle), 0])
        length = spec.leaf_length * (1.07 - 0.43 * t) * (1 + 0.08 * sin(i * 3.4))
        spread = spec.leaf_width * (1.05 - 0.24 * t)
        end = p + side * length * (0.83 - 0.35*t) + (0, 0, length * (0.26 + 0.61 * t))
        leaf(p, end, across, spread, 0.78 + 0.16*t, lod == 0 and i >= leaf_count - 2)
    return g


def template_batch(records, template, uv_cell, bed, lod):
    """Expand placement records into indexed geometry in one vectorized pass."""
    src = np.asarray(template.vertices, dtype=np.float32)
    scale = records["scale"]
    if scale.ndim == 1:
        scale = np.repeat(scale[:, None], 3, axis=1)
    x = scale[:, 0, None] * src[None, :, 0]
    y = scale[:, 1, None] * src[None, :, 1]
    z = scale[:, 2, None] * src[None, :, 2]
    locations = records["position"]
    ca, sa = np.cos(records["heading"][:, None]), np.sin(records["heading"][:, None])
    px, py = locations[:, 0, None] + ca*x - sa*y, locations[:, 1, None] + sa*x + ca*y
    if "vigor" in records.dtype.names:
        ground = bed_sample(bed, lod, locations[:, 0], locations[:, 1])
        pz = z + ground[:, None] - 0.0021
        shade = 0.80 + 0.19 * records["vigor"]
        tints = np.column_stack((shade + 0.04, shade + 0.02, shade - 0.08))
        ao = np.clip(0.46 + 0.56 * src[:, 2] / max(0.001, src[:, 2].max()), 0.4, 1.0)
    else:
        ground = bed_sample(bed, lod, px, py)
        pz = z + ground + locations[:, 2, None]
        tints = records["tint"]
        ao = np.clip(0.67 + 0.33 * src[:, 2] / max(0.001, src[:, 2].max()), 0.55, 1.0)
    pos = np.stack((px, py, pz), axis=-1).reshape(-1, 3)
    face = np.asarray(template.faces, dtype=np.int32)
    faces = (face[None, :, :] + (np.arange(len(records), dtype=np.int32) * len(src))[:, None, None]).reshape(-1, 3)
    uv = np.tile(uv_in(uv_cell, template.uv), (len(records), 1))
    tint = (np.asarray(template.tint, dtype=np.float32)[None, :, :] * tints[:, None, :]).reshape(-1, 3)
    return mesh_arrays(pos, faces, uv, np.minimum(tint, 1), np.tile(ao, len(records)))


def combine(chunks):
    counts = [len(c.position) for c in chunks]
    offsets = np.cumsum([0, *counts[:-1]], dtype=np.int32)
    return MeshData(
        np.concatenate([c.position for c in chunks]),
        np.concatenate([c.faces + offset for c, offset in zip(chunks, offsets, strict=True)]),
        np.concatenate([c.uv for c in chunks]),
        np.concatenate([c.color for c in chunks]),
        np.concatenate([c.ao for c in chunks]),
    )


def moss_geometry(description, specs, bed, lod):
    retained = description.shoots[description.shoots["rank"] < LOD_SHOOT_RETENTION[lod]]
    parts = []
    for i, spec in enumerate(specs):
        records = retained[retained["variant"] == i]
        if len(records):
            parts.append(template_batch(records, shoot_template(spec, lod), detail_cell(spec.palette), bed, lod))
    return combine(parts) if parts else None


def triangulate_template(g):
    g.faces = [tri for face in g.faces
               for tri in ((face[0], face[j], face[j+1]) for j in range(1, len(face)-1))]
    return g


def litter_template(kind, index, lod, seed):
    rng = Random(seed + 1921 * index + 1149 * kind)
    if kind <= 1:
        g = core.fallen_leaf(index, lod, rng)
        if kind == 1:
            phase = rng.uniform(0, tau)
            for i, ((x, y, z), (u, t)) in enumerate(zip(g.vertices, g.uv, strict=True)):
                serration = (0.70 + 0.24 * sin(phase + 22*t + u * 1.7)
                             if abs(u - 0.5) > 0.38 else 1.0)
                g.vertices[i] = (x * serration + 0.004 * sin(t*5 + phase), y * 0.73, z * 0.53)
                shade = 0.62 + 0.31 * rng.random()
                g.tint[i] = (shade, shade * 0.91, shade * 0.84)
        return triangulate_template(g)
    return triangulate_template((core.twig if kind == 2 else core.stone)(index, lod, rng))


def litter_geometry(description, bed, lod):
    records = description.litter.copy()
    # Store placement lift over the continuous analytic field. Sample the
    # triangle bed at each litter vertex to maintain contact across LODs.
    x, y, z = records["position"].T
    records["position"][:, 2] = z - description.field.height(x, y)
    offsets = (6, 16, 26, 32)
    retention = ((1, 1, 1, 1), (0.84, 0.46, 1, 0.88), (0.55, 0.10, 0.77, 0.71))[lod]
    macro = []
    fragments = []
    for kind, count in enumerate(recipe.VARIANT_COUNTS):
        eligible = records[(records["kind"] == kind) & (records["rank"] < retention[kind])]
        for variant in range(count):
            selected = eligible[eligible["variant"] == variant]
            if len(selected):
                template = litter_template(kind, variant, lod, description.field.seed)
                parts = fragments if kind == 1 else macro
                parts.append(template_batch(selected, template, detail_cell(offsets[kind] + variant), bed, lod))
    return combine(macro), combine(fragments)


def mesh_object(name, data, material, collection, *, cast_shadows, lod, profile):
    """Create one mesh through Blender's bulk RNA arrays."""
    mesh = bpy.data.meshes.new(name)
    mesh.vertices.add(len(data.position))
    mesh.loops.add(3 * len(data.faces))
    mesh.polygons.add(len(data.faces))
    mesh.vertices.foreach_set("co", data.position.ravel())
    mesh.polygons.foreach_set("loop_start", np.arange(0, 3 * len(data.faces), 3, dtype=np.int32))
    mesh.polygons.foreach_set("vertices", data.faces.ravel())
    mesh.update(calc_edges=True)
    mesh.polygons.foreach_set("use_smooth", np.ones(len(data.faces), dtype=np.bool_))
    mesh.materials.append(material)
    uv = mesh.uv_layers.new(name="Atlas")
    corners = data.uv[data.faces.ravel()] if data.uv.ndim == 2 else data.uv
    uv.uv.foreach_set("vector", corners.ravel())
    tint = mesh.color_attributes.new(name="Tint", type="FLOAT_COLOR", domain="POINT")
    rgba = np.ones((len(data.color), 4), dtype=np.float32)
    rgba[:, :3] = data.color
    tint.data.foreach_set("color", rgba.ravel())
    mesh.color_attributes.active_color = tint
    ao = mesh.attributes.new("_AO", "FLOAT", "POINT")
    ao.data.foreach_set("value", data.ao)
    obj = bpy.data.objects.new(name, mesh)
    collection.objects.link(obj)
    obj.visible_shadow = cast_shadows
    obj["cast_shadows"] = cast_shadows
    obj["coverage_profile"] = profile
    obj["lod"] = lod
    obj["triangles"] = len(data.faces)
    return obj


def write_descriptions(output, descriptions, specs, seed):
    """Save little-endian placement streams and the tessellation-independent recipe."""
    for desc in descriptions:
        desc.shoots.tofile(output / f"moss_{desc.profile:02d}_shoots.bin")
        desc.litter.tofile(output / f"moss_{desc.profile:02d}_litter.bin")
    metadata = {
        "version": 1, "seed": seed, "size_m": recipe.SIZE, "basis": "Blender XY ground, Z up",
        "field_implementation": "colibri_moss_description.py", "bed_grid": BED_GRID,
        "shoot_lod_rank_cutoff": LOD_SHOOT_RETENTION, "shoot_records": recipe.SHOOT_DTYPE.descr,
        "litter_records": recipe.LITTER_DTYPE.descr, "litter_kinds": recipe.KINDS,
        "shoot_templates": [asdict(spec) for spec in specs],
        "profiles": [
            {"coverage_percent": d.profile, "growth_threshold": d.field.threshold,
             "coverage_measured": d.measured_coverage,
             "shoot_file": f"moss_{d.profile:02d}_shoots.bin", "shoot_count": len(d.shoots),
             "litter_file": f"moss_{d.profile:02d}_litter.bin", "litter_count": len(d.litter)}
            for d in descriptions],
    }
    (output / "moss_descriptions.json").write_text(json.dumps(metadata, indent=2) + "\n", encoding="utf-8")


def perspective(scene, name, eye, target, lens, aperture, resolution):
    camera = bpy.data.cameras.new(name)
    camera.lens = lens
    camera.clip_start = 0.005
    camera.clip_end = 48
    camera.dof.use_dof = aperture is not None
    if aperture:
        camera.dof.aperture_fstop = aperture
        camera.dof.focus_distance = (Vector(target) - Vector(eye)).length
        camera.dof.aperture_blades = 8
    obj = bpy.data.objects.new(name, camera)
    scene.collection.objects.link(obj)
    obj.location = eye
    obj.rotation_euler = (Vector(target) - Vector(eye)).to_track_quat("-Z", "Y").to_euler()
    obj["resolution"] = resolution
    return obj


def preview_studio(scene, description):
    """Set up perspective inspection and ambient woodland lighting."""
    field = description.field
    scene.unit_settings.system = "METRIC"
    scene.render.engine = "CYCLES"
    scene.render.threads_mode = "FIXED"
    scene.render.threads = 12
    scene.cycles.samples = 40
    scene.cycles.use_denoising = True
    scene.cycles.max_bounces = 5
    scene.cycles.diffuse_bounces = 3
    scene.cycles.glossy_bounces = 3
    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGB"
    scene.view_settings.view_transform = "AgX"
    scene.render.resolution_percentage = 100
    scene.world = bpy.data.worlds.new(scene.name + " Canopy")
    scene.world.use_nodes = True
    background = next(n for n in scene.world.node_tree.nodes if n.type == "BACKGROUND")
    background.inputs["Color"].default_value = (0.27, 0.34, 0.43, 1)
    background.inputs["Strength"].default_value = 0.23
    core.area_light(scene, "Soft canopy opening", (-2.4, 0.32, 2.65), (0.4, -0.5, 0), 260, 2.3, (1.0, 0.92, 0.78))
    core.area_light(scene, "Diffuse sky fill", (2.1, -2.0, 2.6), (0, 0, 0), 125, 3.8, (0.78, 0.88, 1.0))

    def point(x, y, lift):
        return (x, y, float(field.height(np.float32(x), np.float32(y))) + lift)

    overhead = core.add_camera(scene, f"{description.profile:02d} Coverage", (0, 0, 0), (0, 0, 9.0), 5.18)
    overhead["resolution"] = (850, 850)
    ground = perspective(scene, f"{description.profile:02d} Ground", point(-1.92, -1.84, 0.315),
                         point(-1.36, -1.13, 0.021), 58, 14.0, (1450, 960))
    grazing = perspective(scene, f"{description.profile:02d} Grazing", point(-1.78, -1.61, 0.131),
                          point(-1.47, -1.18, 0.012), 94, 13.0, (1450, 900))

    # Pick a moss-rich macro target with a nearby piece of intact litter for scale.
    litter = description.litter
    is_leaf = litter["kind"] == 0
    px, py = litter["position"][is_leaf, :2].T
    scale = litter["scale"][is_leaf, 0]
    density = field.coverage(px, py)
    interior = np.maximum(np.abs(px), np.abs(py)) < 1.7
    selected = int(np.argmax((0.55 * density + 0.30 * scale + 0.15 * litter["rank"][is_leaf]) * interior))
    x, y = float(px[selected]), float(py[selected])
    macro = perspective(scene, f"{description.profile:02d} Macro", point(x - 0.19, y - 0.29, 0.252),
                        point(x + 0.040, y + 0.027, 0.014), 63, 18.0, (1450, 1000))
    detail = perspective(scene, f"{description.profile:02d} Shoot Detail", point(x + 0.005, y - 0.110, 0.113),
                         point(x + 0.096, y + 0.035, 0.010), 72, 18.0, (1450, 1000))
    scene.camera = grazing
    return {key: obj.name for key, obj in zip(("coverage", "ground", "grazing", "macro", "shoot_detail"),
                                              (overhead, ground, grazing, macro, detail), strict=True)}


def compile_surface(output=DEFAULT_OUTPUT, seed=recipe.DEFAULT_SEED, *, standalone=False):
    """Compile the four five-metre coverage scenes and save a standalone blend."""
    output = Path(output).resolve()
    output.mkdir(parents=True, exist_ok=True)
    if any(bpy.data.scenes.get(scene_name(p)) for p in recipe.PROFILES):
        raise ValueError("Moss coverage scenes already exist in this file. Build from a fresh Blender file.")
    startup = bpy.context.scene
    clean_startup = (standalone and bpy.app.background and not bpy.data.filepath and len(bpy.data.scenes) == 1
                     and {obj.name for obj in startup.objects} in (set(), {"Camera", "Cube", "Light"}))
    if any(bpy.data.scenes.get(scene_name(p)) for p in recipe.PROFILES):
        raise ValueError("Moss scenes already exist in Blender. Compile into a fresh file.")
    start = perf_counter()
    descriptions = recipe.describe(seed)
    specs = recipe.shoot_recipes(seed)
    write_descriptions(output, descriptions, specs, seed)
    describe_seconds = perf_counter() - start
    print(f"Descriptions ready in {describe_seconds:.2f} s", flush=True)
    mark = perf_counter()
    material = core.surface_material(atlas_textures(descriptions, output, seed))
    material.name = "Colibri Moss Shared Atlas"
    atlas_seconds = perf_counter() - mark
    print(f"Shared atlases ready in {atlas_seconds:.2f} s", flush=True)
    timings = {"descriptions_s": describe_seconds, "atlases_s": atlas_seconds, "profiles": {}}
    scenes = []
    for desc in descriptions:
        mark = perf_counter()
        scene = bpy.data.scenes.new(scene_name(desc.profile))
        scene["seed"] = seed
        scene["coverage_profile"] = desc.profile
        scene["measured_coverage"] = desc.measured_coverage
        scene["surface_size_m"] = recipe.SIZE
        cameras = preview_studio(scene, desc)
        scene["preview_cameras"] = cameras
        scenes.append(scene)
        profile = {}
        for lod in range(3):
            level = core.child_collection(scene.collection, lod_name(desc.profile, lod))
            level.hide_render = level.hide_viewport = lod != 0
            prefix = f"moss_{desc.profile:02d}_lod{lod}"
            bed = bed_grid(desc, lod)
            obj = mesh_object(prefix + "_bed", bed, material, level, cast_shadows=True, lod=lod, profile=desc.profile)
            litter, fragments = litter_geometry(desc, bed, lod)
            leaf = mesh_object(prefix + "_litter", litter, material,
                               level, cast_shadows=True, lod=lod, profile=desc.profile)
            debris = mesh_object(prefix + "_fragments", fragments, material,
                                 level, cast_shadows=False, lod=lod, profile=desc.profile)
            meshes = [obj, leaf, debris]
            micro = moss_geometry(desc, specs, bed, lod)
            if micro is not None:
                obj = mesh_object(prefix + "_shoots", micro, material, level,
                                  cast_shadows=False, lod=lod, profile=desc.profile)
                meshes.append(obj)
            profile[str(lod)] = {
                "triangles": sum(obj["triangles"] for obj in meshes),
                "source_vertices": sum(len(obj.data.vertices) for obj in meshes),
                "shoot_triangles": 0 if micro is None else len(micro.faces),
                "roles": {obj.name.rsplit("_", 1)[1]: {"triangles": obj["triangles"], "vertices": len(obj.data.vertices),
                                                       "cast_shadows": bool(obj["cast_shadows"])}
                          for obj in meshes},
            }
        timings["profiles"][str(desc.profile)] = {"build_s": perf_counter() - mark, "lods": profile}
        print(f"Moss {desc.profile}% — {profile['0']['triangles']:,} near triangles in {perf_counter() - mark:.2f} s", flush=True)
    timings["generation_s"] = perf_counter() - start
    mark = perf_counter()
    path = output / "colibri_moss_surface.blend"
    if bpy.context.window:
        bpy.context.window.scene = bpy.data.scenes[scene_name(90)]
    if clean_startup:
        bpy.data.scenes.remove(startup)
        preferences = bpy.context.preferences.filepaths
        save_version = preferences.save_version
        try:
            preferences.save_version = 0
            bpy.ops.wm.save_as_mainfile(filepath=str(path), compress=True)
        finally:
            preferences.save_version = save_version
    else:
        # A build run inside an existing scene writes only the four new scenes
        # and their dependencies to its output, keeping the open file separate.
        bpy.data.libraries.write(str(path), set(scenes), fake_user=True, compress=True)
    timings["save_blend_s"] = perf_counter() - mark
    (output / "moss_build.json").write_text(json.dumps(timings, indent=2) + "\n", encoding="utf-8")
    if bpy.context.window:
        bpy.context.window.scene = bpy.data.scenes[scene_name(90)]
        for area in bpy.context.window.screen.areas:
            if area.type == "VIEW_3D":
                area.spaces.active.region_3d.view_perspective = "CAMERA"
    return path


def render_surface(output, profile, view, lod=0, samples=40, scale=100):
    """Render a named view from a generated scene at the selected mesh LOD."""
    output = Path(output).resolve()
    output.mkdir(parents=True, exist_ok=True)
    scene = bpy.data.scenes[scene_name(profile)]
    cameras = scene["preview_cameras"]
    camera = scene.objects[cameras[view]]
    levels = [bpy.data.collections[lod_name(profile, i)] for i in range(3)]
    previous = [(level.hide_render, level.hide_viewport) for level in levels]
    render = scene.render
    old_camera, old_path, old_samples = scene.camera, render.filepath, scene.cycles.samples
    old_size = (render.resolution_x, render.resolution_y, render.resolution_percentage)
    path = output / f"moss_{profile:02d}_{view}_lod{lod}.png"
    material = next(iter(levels[0].objects)).data.materials[0]
    nodes, links = material.node_tree.nodes, material.node_tree.links
    bsdf = next(node for node in nodes if node.type == "BSDF_PRINCIPLED")
    base = bsdf.inputs["Base Color"]
    pigment = base.links[0].from_socket
    visibility = nodes.new("ShaderNodeAttribute")
    visibility.attribute_name = "_AO"
    preview = nodes.new("ShaderNodeMix")
    preview.data_type = "RGBA"
    preview.blend_type = "MULTIPLY"
    preview.inputs[0].default_value = 0.67
    links.new(pigment, preview.inputs[6])
    links.new(visibility.outputs["Fac"], preview.inputs[7])
    links.new(preview.outputs[2], base)
    try:
        for i, level in enumerate(levels):
            level.hide_render = level.hide_viewport = i != lod
        scene.camera = camera
        render.resolution_x, render.resolution_y = camera["resolution"]
        render.resolution_percentage = scale
        render.filepath = str(path)
        scene.cycles.samples = samples
        bpy.ops.render.render(write_still=True, scene=scene.name)
    finally:
        nodes.remove(preview)
        nodes.remove(visibility)
        links.new(pigment, base)
        scene.camera, render.filepath, scene.cycles.samples = old_camera, old_path, old_samples
        render.resolution_x, render.resolution_y, render.resolution_percentage = old_size
        for level, (hide_render, hide_viewport) in zip(levels, previous, strict=True):
            level.hide_render, level.hide_viewport = hide_render, hide_viewport
    return path


COMPONENT_BYTES = {5120: 1, 5121: 1, 5122: 2, 5123: 2, 5125: 4, 5126: 4}
COMPONENT_COUNTS = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4}


def glb_metrics(path):
    """Measure actual exported GPU attribute and index payload bytes per profile."""
    with path.open("rb") as file:
        magic, version, _, size, kind = struct.unpack("<4sIIII", file.read(20))
        if (magic, version, kind) != (b"glTF", 2, 0x4E4F534A):
            raise ValueError(f"{path} is not a glTF 2.0 GLB")
        document = json.loads(file.read(size))
    if len(document["materials"]) != 1 or len(document["images"]) != 3:
        raise ValueError(f"{path} must use one shared material and three shared atlases")
    profiles = {}

    def bytes_for(a):
        return a["count"] * COMPONENT_BYTES[a["componentType"]] * COMPONENT_COUNTS[a["type"]]

    for node in document["nodes"]:
        if "mesh" not in node:
            continue
        extras = node["extras"]
        p = str(extras["coverage_profile"])
        role = node["name"].rsplit("_", 2)[1]
        entry = profiles.setdefault(p, {"triangles": 0, "vertices": 0, "vertex_bytes": 0, "index_bytes": 0, "roles": {}})
        primitive, = document["meshes"][node["mesh"]]["primitives"]
        attrs = {key: document["accessors"][value] for key, value in primitive["attributes"].items()}
        if not {"POSITION", "NORMAL", "TANGENT", "TEXCOORD_0", "COLOR_0", "_AO"} <= attrs.keys():
            raise ValueError(f"Missing vertex attributes in {node['name']}")
        indices = document["accessors"][primitive["indices"]]
        mesh = {"triangles": indices["count"] // 3, "vertices": attrs["POSITION"]["count"],
                "vertex_bytes": sum(bytes_for(a) for a in attrs.values()), "index_bytes": bytes_for(indices),
                "cast_shadows": bool(extras["cast_shadows"])}
        if role in {"shoots", "fragments"} and mesh["cast_shadows"]:
            raise ValueError(f"Unexpected dynamic shadow flag on {node['name']}")
        for key in ("triangles", "vertices", "vertex_bytes", "index_bytes"):
            entry[key] += mesh[key]
        entry["roles"][role] = mesh
    return {"profiles": profiles, "disk_bytes": path.stat().st_size,
            "embedded_texture_bytes": sum(document["bufferViews"][img["bufferView"]]["byteLength"]
                                          for img in document["images"])}


def export_surface(output, lods=(0, 1, 2)):
    """Export glTF packs, preserving separate shadow policy for the microgeometry."""
    output = Path(output).resolve()
    output.mkdir(parents=True, exist_ok=True)
    stage = bpy.data.scenes.new("Moss Export Stage")
    window = bpy.context.window
    previous = window.scene
    window.scene = stage
    stats = {}
    try:
        for lod in lods:
            collection = core.child_collection(stage.collection, f"Moss Export LOD {lod}")
            try:
                for i, profile in enumerate(recipe.PROFILES):
                    for obj in bpy.data.collections[lod_name(profile, lod)].objects:
                        duplicate = obj.copy()
                        duplicate.name = obj.name + "_export"
                        duplicate.location.x += (i % 2 - 0.5) * 5.20
                        duplicate.location.y += (i // 2 - 0.5) * 5.20
                        collection.objects.link(duplicate)
                bpy.context.view_layer.update()
                path = output / f"colibri_moss_lod{lod}.glb"
                mark = perf_counter()
                result = bpy.ops.export_scene.gltf(
                    filepath=str(path), export_format="GLB", collection=collection.name, use_active_scene=True,
                    export_materials="EXPORT", export_extras=True, export_attributes=True,
                    export_vertex_color="ACTIVE", export_texcoords=True,
                    export_normals=True, export_tangents=True, export_animations=False,
                    export_cameras=False, export_lights=False)
                if "FINISHED" not in result:
                    raise RuntimeError(f"Export failed for {path}")
                metrics = glb_metrics(path)
                metrics["export_s"] = perf_counter() - mark
                stats[str(lod)] = metrics
            finally:
                for obj in list(collection.objects):
                    bpy.data.objects.remove(obj, do_unlink=True)
                bpy.data.collections.remove(collection)
    finally:
        window.scene = previous
        bpy.data.scenes.remove(stage)
    texels = sum(max(1, ATLAS // (2**level))**2 for level in range(ATLAS.bit_length()))
    textures = {"atlas_count": 3, "resolution": [ATLAS, ATLAS],
                "gpu_rgba8_bytes_no_mips": 3 * ATLAS**2 * 4, "gpu_rgba8_bytes_with_mips": 3 * texels * 4,
                "gpu_bc7_bc5_bc7_bytes_with_mips": 3 * sum(
                    max(1, (ATLAS // (2**level) + 3) // 4)**2 * 16 for level in range(ATLAS.bit_length()))}
    report = {"textures_shared_across_profiles_and_lods": textures, "lods": stats}
    (output / "moss_export.json").write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=DEFAULT_OUTPUT)
    parser.add_argument("--seed", type=int, default=recipe.DEFAULT_SEED)
    parser.add_argument("--export", action="store_true")
    parser.add_argument("--profile", type=int, choices=recipe.PROFILES, default=90)
    parser.add_argument("--lod", type=int, choices=range(3))
    parser.add_argument("--preview", choices=("coverage", "ground", "grazing", "macro", "shoot_detail"))
    parser.add_argument("--samples", type=int, default=40)
    parser.add_argument("--scale", type=int, default=100)
    args = parser.parse_args(sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else [])
    if args.export:
        export_surface(args.output, (0, 1, 2) if args.lod is None else (args.lod,))
    elif args.preview:
        render_surface(args.output, args.profile, args.preview, args.lod or 0, args.samples, args.scale)
    else:
        compile_surface(args.output, args.seed, standalone=True)


if __name__ == "__main__":
    main()
