"""Generate and export the Colibri forest-floor prototype with Blender 5.3.

Invoke with blender -b --python tools/colibri_surface_compiler.py -- --help.
The API can also be imported in Blender by a Python editor or MCP.
"""

import argparse
from array import array
from dataclasses import dataclass, field
import json
from math import cos, exp, hypot, pi, sin, sqrt, tau
from pathlib import Path
from random import Random
import struct
import sys
import zlib

import bpy
import numpy as np
from mathutils import Quaternion, Vector
from mathutils.bvhtree import BVHTree


DEFAULT_SEED = 238061
PATCH_COUNT = 20
COLLECTION = "Colibri Surface Compiler"
TILE = 256
ATLAS_SIZE = 8 * TILE
GUTTER = 12

# Colors are authored in sRGB. Each variant keeps its own shaded texture cell.
PALETTES = {
    "Moss": ("536028", "40552c", "787938", "586a3a", "475f23", "656126", "647a3d", "384a2c"),
    "Leaf": ("9a613d", "84563e", "b58a48", "805034", "b18347", "985831", "765140", "aa733f", "745f39", "975837"),
    "Twig": ("64513f", "766758", "514539", "71604b", "5a4a3e", "8b7256"),
    "Grass": ("646b36", "798345", "526738", "8c8651", "586837", "788750"),
    "Stone": ("666459", "817e6b", "6e6b66", "82786a"),
    "Plant": ("5b793e", "4f733c", "607f46", "526942"),
}
LABELS = {
    "Moss": ("Feather", "Cushion", "Dry Cushion", "Fern Moss", "Sheet", "Golden", "Haircap", "Wet Sheet"),
    "Leaf": ("Beech", "Elm", "Aspen", "Oak", "Birch", "Maple", "Hazel", "Chestnut", "Willow", "Sycamore"),
    "Twig": ("Birch Bark", "Pale Fork", "Dark Fork", "Split", "Bark Branch", "Weathered"),
    "Grass": ("Wood Sedge", "Bentgrass", "Rush", "Dry Sedge", "Wood Millet", "Fescue"),
    "Stone": ("Slate", "Quartzite", "Granite", "Sandstone"),
    "Plant": ("Wood Sorrel", "Fern Seedling", "Wild Strawberry", "Wood Violet"),
}


@dataclass
class Geometry:
    vertices: list = field(default_factory=list)
    faces: list = field(default_factory=list)
    uv: list = field(default_factory=list)
    tint: list = field(default_factory=list)

    def vertex(self, point, uv, tint=(1, 1, 1)):
        index = len(self.vertices)
        self.vertices.append(tuple(point))
        self.uv.append(uv)
        self.tint.append(tint)
        return index

    def append(self, source, position, angle, scale, color, cell):
        offset = len(self.vertices)
        ca, sa = cos(angle), sin(angle)
        ox, oy, z0 = position
        sx, sy, sz = scale
        for (x, y, z), uv, tint in zip(source.vertices, source.uv, source.tint, strict=True):
            self.vertices.append((ox + ca * x * sx - sa * y * sy, oy + sa * x * sx + ca * y * sy, z0 + z * sz))
            self.uv.append(atlas_uv(cell, uv))
            self.tint.append(tuple(min(1.0, a * b) for a, b in zip(tint, color, strict=True)))
        self.faces.extend(tuple(offset + index for index in face) for face in source.faces)


@dataclass
class Asset:
    kind: str
    variant: int
    meshes: tuple
    cell: tuple
    radius: float

    @property
    def name(self):
        return f"{self.kind} {self.variant + 1:02d} · {LABELS[self.kind][self.variant]}"


@dataclass
class Placement:
    asset: Asset
    position: tuple
    angle: float
    scale: tuple
    tint: tuple


def atlas_uv(cell, uv):
    x, y, side = cell
    size = side * TILE - 2 * GUTTER
    return ((x * TILE + GUTTER + uv[0] * size) / ATLAS_SIZE,
            (y * TILE + GUTTER + uv[1] * size) / ATLAS_SIZE)


def grid_faces(geometry, rows):
    for lower, upper in zip(rows, rows[1:]):
        for a, b, c, d in zip(lower, lower[1:], upper, upper[1:]):
            geometry.faces.append((a, b, d, c))


def blade(geometry, center, width, segments, cross=3, width_profile=None, rib=0.12):
    """Build a tapered, cambered leaf surface with an explicit silhouette."""
    rows = []
    for row in range(segments):
        t = row / segments
        pos, axis = center(t)
        axis_x, axis_y = axis
        w = width * (width_profile(t, row) if width_profile else sin(pi * (0.06 + 0.94 * t)) ** 0.75)
        points = []
        for column in range(cross):
            u = column / (cross - 1)
            s = (u - 0.5) * 2
            tint = 1 - 0.14 * t - 0.055 * abs(s)
            points.append(geometry.vertex(
                (pos[0] + axis_x * s * w, pos[1] + axis_y * s * w, pos[2] - rib * w * abs(s)),
                (u, t), (tint, tint, min(1, tint + t * 0.03))))
        rows.append(points)
    grid_faces(geometry, rows)
    # Blade sides point to the right of forward, giving an upward winding.
    end, _ = center(1)
    tip = geometry.vertex(end, (0.5, 1), (0.84, 0.84, 0.87))
    geometry.faces.extend((a, b, tip) for a, b in zip(rows[-1], rows[-1][1:]))


def tube(geometry, centers, radii, sides, rng, bark=True):
    rows = []
    prev = None
    around = [rng.uniform(0.82, 1.16) for _ in range(sides)]
    for row, (position, radius) in enumerate(zip(centers, radii, strict=True)):
        start = Vector(centers[max(0, row - 1)])
        end = Vector(centers[min(len(centers) - 1, row + 1)])
        tangent = (end - start).normalized()
        normal = tangent.cross(Vector((0, 0, 1))).normalized()
        if normal.length_squared < 0.01:
            normal = tangent.cross(Vector((0, 1, 0))).normalized()
        if prev is not None and normal.dot(prev) < 0:
            normal.negate()
        prev = normal
        across = tangent.cross(normal)
        vertices = []
        for side in range(sides + 1):
            angle = tau * side / sides
            radial = cos(angle) * normal + sin(angle) * across
            distance = radius * around[side % sides]
            color = 0.81 + 0.16 * around[side % sides] / 1.16
            uv = (side / sides, row / (len(centers) - 1)) if bark else (0.5, 0.35 + row * 0.04)
            vertices.append(geometry.vertex(Vector(position) + radial * distance, uv, (color, color, color)))
        rows.append(vertices)
    grid_faces(geometry, rows)
    for row, reverse in ((0, True), (-1, False)):
        ring = rows[row][:-1]
        geometry.faces.append(tuple(reversed(ring)) if reverse else tuple(ring))


def fallen_leaf(index, lod, rng):
    geometry = Geometry()
    length, width = (
        (0.103, 0.026), (0.096, 0.030), (0.076, 0.033), (0.122, 0.038), (0.072, 0.027),
        (0.106, 0.055), (0.091, 0.037), (0.125, 0.023), (0.110, 0.014), (0.113, 0.049),
    )[index]
    curl = rng.uniform(0.006, 0.022)
    skew = rng.uniform(-0.022, 0.022)
    phase = rng.uniform(0, tau)
    side_ripple = rng.uniform(0.10, 0.31)
    lobes = {3: 3.6, 5: 2.45, 9: 2.8}
    segments = ((12 if index in lobes else 8), (8 if index in lobes else 6), 4)[lod]

    def center(t):
        return ((skew * sin(pi * t), (t - 0.49) * length,
                 0.006 + curl * (0.73 * t**4 + 0.38 * (1 - t)**6 + 0.30 * sin(pi * t) ** 2)),
                (1, -0.22 * skew / length * cos(pi * t)))

    def profile(t, row):
        envelope = sin(pi * (0.035 + 0.965 * t)) ** (0.58 if index in (2, 6) else 0.90)
        if index in lobes:
            silhouette = 0.73 + 0.25 * sin(t * lobes[index] * tau - 0.3)
            return envelope * silhouette
        return envelope * (1 + side_ripple * 0.35 * sin(row * 2.7 + phase))

    blade(geometry, center, width, segments, cross=(3, 3, 2)[lod], width_profile=profile, rib=0.24)
    if lod < 2:
        for i, (x, y, z) in enumerate(geometry.vertices[:-1]):
            s = geometry.uv[i][0] - 0.5
            z += abs(s) * curl * sin(i * 0.82 + phase)
            geometry.vertices[i] = (x, y, max(0.002, z))
    if lod == 0:
        tube(geometry, [(0, -length * 0.63, 0.004), (0, -length * 0.52, 0.006),
                        center(0.12)[0]], [0.00055, 0.00075, 0.00034], 3, rng)
    return geometry


def twig(index, lod, rng):
    geometry = Geometry()
    length = (0.135, 0.19, 0.23, 0.18, 0.29, 0.151)[index]
    thickness = (0.0038, 0.005, 0.0065, 0.0053, 0.0075, 0.0041)[index]
    bends = tuple(rng.uniform(-0.017, 0.017) for _ in range(3))
    fork_angles = (rng.uniform(0.32, 0.85), rng.uniform(0.32, 0.85))
    count = (6, 4, 3)[lod]
    sides = (6, 5, 3)[lod]

    def stem(t):
        return (bends[0] * sin(t * pi) + bends[1] * (t - 0.4) ** 2,
                length * (t - 0.5), thickness + (0.015 + bends[2] * 0.4) * sin(t * pi) + 0.010 * t**4)

    fractions = [i / (count - 1) for i in range(count)]
    tube(geometry, [stem(t) for t in fractions],
         [thickness * (1 - 0.76 * t) for t in fractions], sides, rng)
    forks = (0, 1, 2, 1, 2, 1)[index]
    for branch in range(forks if lod == 0 else min(1, forks)):
        origin = stem(0.40 + branch * 0.23)
        direction = fork_angles[branch] * (1 if branch == 0 else -1)
        branch_length = length * (0.38 if branch == 0 else 0.28)
        times = (0, 0.42, 0.75, 1) if lod == 0 else (0, 0.55, 1)
        centers = [(origin[0] + sin(direction) * t * branch_length,
                    origin[1] + cos(direction) * t * branch_length,
                    origin[2] + t * (0.024 - 0.008 * t)) for t in times]
        tube(geometry, centers, [thickness * (0.59 - 0.51 * t) for t in times], max(3, sides - 1), rng)
    return geometry


def mound(geometry, origin, radius, height, sides, rings, phase, rock=False):
    ox, oy, oz = origin
    rows = []
    for i in range(rings):
        t = i / rings
        radial = (1 - t) ** 0.61
        row = []
        for j in range(sides):
            a = tau * j / sides
            scallop = 1 + (0.11 if rock else 0.19) * sin(3 * a + phase) + 0.075 * cos(5 * a - phase)
            x = radial * cos(a) * scallop
            y = radial * sin(a) * scallop
            peak = t + (0.13 if rock else 0.16) * t * sin(a * 2 + phase) + 0.08 * t * cos(a * 4)
            z = -0.001 + height * peak
            color = 0.76 + 0.19 * sqrt(t) + 0.045 * cos(a * 2 + phase)
            row.append(geometry.vertex((ox + x * radius[0], oy + y * radius[1], oz + z),
                                       (0.5 + 0.40 * x, 0.5 + 0.40 * y), (color, color, color)))
        rows.append(row + row[:1])
    grid_faces(geometry, rows)
    top = geometry.vertex((ox + cos(phase) * radius[0] * 0.14, oy + sin(phase) * radius[1] * 0.14,
                           oz + height * 0.91), (0.5, 0.5), (0.96, 0.96, 0.96))
    geometry.faces.extend((a, b, top) for a, b in zip(rows[-1], rows[-1][1:]))


def moss(index, lod, rng):
    geometry = Geometry()
    spread = (0.069, 0.053, 0.064, 0.077, 0.095, 0.061, 0.058, 0.092)[index]
    high = (0.019, 0.034, 0.030, 0.019, 0.012, 0.029, 0.025, 0.013)[index]
    lobes = []
    for k in range(8):
        a = rng.uniform(0, tau)
        offset = rng.uniform(0.3, 0.78) * spread if k else 0
        radius = spread * (rng.uniform(0.27, 0.42) if k else 0.72)
        lobes.append(((offset * cos(a), offset * sin(a) * 0.77, 0),
                      (radius, radius * rng.uniform(0.62, 0.92)),
                      high * rng.uniform(0.37, 0.88) if k else high, a))
    lobe_count = (5, 4, 2)[lod]
    for k, (origin, radius, height, phase) in enumerate(lobes[:lobe_count]):
        rings = 2 if lod == 0 and k < 2 else 1
        mound(geometry, origin, radius, height, (7, 6, 5)[lod], rings, phase)
    if lod < 2:
        for k in range((21, 8)[lod]):
            origin, radius, height, _ = rng.choice(lobes[:lobe_count])
            a = rng.uniform(0, tau)
            r = rng.uniform(0.12, 0.93)
            p = (origin[0] + radius[0] * cos(a) * r, origin[1] + radius[1] * sin(a) * r,
                 height * (1 - r**1.64) * 0.85)
            lean = rng.uniform(0.002, 0.013)
            lift = rng.uniform(0.004, 0.010)
            width = rng.uniform(0.0010, 0.0021)
            blade(geometry, lambda t: ((p[0] + lean * t * cos(a), p[1] + lean * t * sin(a),
                                         p[2] + lift * t), (sin(a), -cos(a))),
                  width, 2 if lod == 0 and k % 3 == 0 else 1, 2, rib=0.05)
    return geometry


def stone(index, lod, rng):
    geometry = Geometry()
    x = (0.044, 0.033, 0.028, 0.052)[index]
    y = (0.026, 0.022, 0.026, 0.036)[index]
    h = (0.015, 0.027, 0.034, 0.018)[index]
    mound(geometry, (0, 0, 0), (x, y), h, (9, 7, 5)[lod], (3, 2, 2)[lod], rng.uniform(0, tau), rock=True)
    return geometry


def grass(index, lod, rng):
    geometry = Geometry()
    blades = []
    base_height = (0.105, 0.130, 0.151, 0.105, 0.165, 0.11)[index]
    base_width = (0.0047, 0.0028, 0.0026, 0.0041, 0.0043, 0.0021)[index]
    for k in range((13, 16, 11, 12, 10, 18)[index]):
        angle = k * 2.39996323 + rng.uniform(-0.35, 0.35)
        blades.append((angle, base_height * rng.uniform(0.42, 1.14),
                       rng.uniform(0.022, 0.081), base_width * rng.uniform(0.54, 1.23),
                       rng.uniform(-0.006, 0.006), rng.uniform(-0.006, 0.006)))
    for angle, height, lean, width, x, y in blades[:(len(blades), 8, 5)[lod]]:
        dx, dy = cos(angle), sin(angle)

        def center(t):
            out = t * 0.011 + lean * t**1.72
            z = height * (1.69 * t - 0.77 * t**2 - lean * 2.8 * t**3)
            return ((x + out * dx, y + out * dy, z), (dy, -dx))

        blade(geometry, center, width, (5, 4, 2)[lod], 2,
              width_profile=lambda t, _: (0.48 + 1.9 * t) * (1 - t) ** 0.69, rib=0.24)
    return geometry


def plant(index, lod, rng):
    geometry = Geometry()
    phase = rng.uniform(0, tau)
    for stem_index in range((5, 5, 5, 6)[index]):
        a = phase + stem_index * 2.39996323
        height = rng.uniform(0.065, 0.129)
        reach = rng.uniform(0.054, 0.118)
        if stem_index >= (6, 4, 3)[lod]:
            continue
        dx, dy = cos(a), sin(a)

        def stem(t):
            return Vector((dx * reach * t**1.31, dy * reach * t**1.31,
                           height * (1.46 * t - 0.49 * t**3)))

        def leaflet(root, angle, length, width, lift, profile):
            px, py = cos(angle), sin(angle)

            def center(t):
                return ((root.x + px * length * t, root.y + py * length * t,
                         root.z + lift * t + 0.008 * sin(pi * t)), (py, -px))

            segments = (4, 3, 2) if index == 1 else (5, 4, 3)
            cross = 2 if index == 1 or lod > 0 else 3
            blade(geometry, center, width, segments[lod], cross, width_profile=profile, rib=0.30)

        stem_count = (4, 3, 2)[lod]
        times = [k / (stem_count - 1) for k in range(stem_count)]
        tube(geometry, [stem(t) for t in times], [0.0015 * (1 - t * 0.63) for t in times],
             (4, 3, 3)[lod], Random(12), bark=False)
        if index == 1:
            pairs = (7, 5, 3)[lod]
            for k in range(pairs):
                t = 0.24 + 0.69 * k / pairs
                for side in (-1, 1):
                    leaflet(stem(t), a + side * (1.14 - 0.49 * t), 0.047 * (1 - 0.75 * t),
                            0.0045 * (1 - 0.50 * t), -0.014 * t, None)
            leaflet(stem(0.9), a, 0.026, 0.0033, -0.004, None)
        elif index == 3:
            leaflet(stem(1), a, 0.054, 0.029, -0.016,
                    lambda t, _: sin(pi * (0.29 + 0.71 * t)) ** 0.86 * (0.78 + 0.28 * sin(pi * t)))
        else:
            for side in (-1, 0, 1):
                length = (0.039 if index == 0 else 0.054) * (1.14 if side == 0 else 0.87)
                leaflet(stem(1), a + side * 0.92, length, 0.017 if index == 0 else 0.019, -0.016,
                        lambda t, k: sin(pi * (0.07 + 0.93 * t)) ** 0.63 *
                        (1 + (0.095 if index == 2 else 0.025) * sin(k * 3.2)))
    return geometry


BUILDERS = {"Moss": moss, "Leaf": fallen_leaf, "Twig": twig, "Grass": grass, "Stone": stone, "Plant": plant}


def library(seed):
    """Return all 38 reusable local-space variants, each with three meshes."""
    cells = iter((x, y, 1) for y in range(8) for x in range(8) if x >= 4 or y >= 4)
    assets = {}
    for kind, labels in LABELS.items():
        assets[kind] = []
        for index in range(len(labels)):
            geometry_seed = seed + list(LABELS).index(kind) * 10009 + index * 4177
            meshes = tuple(BUILDERS[kind](index, lod, Random(geometry_seed)) for lod in range(3))
            radius = max(hypot(x, y) for mesh in meshes for x, y, _ in mesh.vertices)
            assets[kind].append(Asset(kind, index, meshes, next(cells), radius))
    return assets


def smoothstep(t):
    return t * t * (3 - 2 * t)


def value_noise(u, v, size, seed):
    """Smooth 2D value noise for texture synthesis."""
    points = np.random.default_rng(seed).random((size + 2, size + 2)).astype(np.float32)
    pu, pv = np.clip(u * size, 0, size), np.clip(v * size, 0, size)
    x, y = pu.astype(int), pv.astype(int)
    fu, fv = smoothstep(pu - x), smoothstep(pv - y)
    lo = points[y, x] * (1 - fu) + points[y, x + 1] * fu
    hi = points[y + 1, x] * (1 - fu) + points[y + 1, x + 1] * fu
    return lo * (1 - fv) + hi * fv


def rgb(code):
    return np.array([int(code[i:i + 2], 16) / 255 for i in (0, 2, 4)])


def soil_litter(color, height, rng):
    """Put millimetre-scale bark flakes and leaf fragments in the soil atlas."""
    width = len(height)
    colors = [rgb(code) for code in ("6d5639", "453b2f", "785437", "39332b", "5f5939", "886a49")]
    for _ in range(940):
        x, y = rng.integers(0, width, size=2)
        long_axis = rng.uniform(2, 14)
        cross_axis = long_axis * rng.uniform(0.13, 0.69)
        angle, wave = rng.uniform(0, tau, size=2)
        radius = int(long_axis) + 3
        x0, x1 = max(0, x - radius), min(width, x + radius + 1)
        y0, y1 = max(0, y - radius), min(width, y + radius + 1)
        dx, dy = np.meshgrid(np.arange(x0, x1) - x, np.arange(y0, y1) - y)
        along = (dx * cos(angle) + dy * sin(angle)) / long_axis
        cross = (-dx * sin(angle) + dy * cos(angle)) / cross_axis
        profile = np.abs(along) ** 1.65 + np.abs(cross) ** 1.31
        profile += 0.16 * np.sin(wave + along * 7 + cross * 3)
        alpha = np.clip((1 - profile) * 2.8, 0, rng.uniform(0.34, 0.88))
        pigment = colors[rng.integers(len(colors))] * rng.uniform(0.72, 1.18)
        grain = 0.90 + 0.13 * rng.random(alpha.shape)
        color[y0:y1, x0:x1] *= 1 - alpha[..., None]
        color[y0:y1, x0:x1] += pigment * (alpha * grain)[..., None]
        height[y0:y1, x0:x1] += 0.15 * alpha * (1 - 0.4 * np.abs(cross))


def texture_cell(kind, variant, width, seed):
    s = np.linspace(0, 1, width, dtype=np.float32)
    u, v = np.meshgrid(s, s)
    rr = np.random.default_rng(seed)
    big = value_noise(u, v, 7, seed + 1)
    medium = value_noise(u, v, 25, seed + 2)
    fine = value_noise(u, v, 78 if width < 400 else 268, seed + 3)
    grit = rr.random((width, width), dtype=np.float32)
    height = 0.45 * medium + 0.28 * fine + 0.12 * grit
    mult = 0.76 + 0.35 * big + 0.22 * medium + 0.15 * fine
    base = rgb(PALETTES[kind][variant] if kind in PALETTES else "423529")
    rough = 0.82 + 0.10 * medium
    if kind == "Soil":
        flecks = np.maximum(0, medium - 0.52) ** 1.5 * (0.7 + 0.9 * fine)
        hue = np.clip((big - 0.36) * 0.85, 0, 1)
        base = base + hue[..., None] * (rgb("594933") - base)
        mult = 0.57 + 0.36 * big + 0.26 * medium + 0.39 * fine + 0.21 * grit + 0.42 * flecks
        height = 0.30 * big + 0.35 * medium + 0.45 * fine + 0.14 * grit + 0.35 * flecks
    if kind == "Moss":
        nuclei = value_noise(u, v, 49, seed + 4)
        stalks = value_noise(np.clip(u + 0.034 * big, 0, 1), v, 101, seed + 5)
        tips = np.maximum(0, nuclei + stalks * 0.66 - 0.80) ** 2
        height = 0.28 * big + 0.21 * medium + 0.46 * tips + 0.24 * fine
        mult = 0.50 + 0.39 * big + 0.30 * medium + 0.32 * nuclei + 0.40 * tips + 0.12 * grit
        base = base + tips[..., None] * rgb("43441b")
    if kind in {"Leaf", "Plant"}:
        side = np.abs(u - 0.5) * 2
        vein_offset = v * (8.5 + variant * 0.38) - side * (1.34 + 1.45 * v) + (big - 0.5) * 0.17
        vein = np.maximum(0, 1 - 11 * np.abs(vein_offset - np.round(vein_offset))) * (1 - 0.69 * side)
        midrib = np.exp(-side * (27 + 230 * v))
        spotted = np.maximum(0, medium + fine * 0.5 - 1.06) * (0.8 if kind == "Leaf" else 0.22)
        mult = mult - 0.27 * side**4 - 0.11 * v - spotted + 0.19 * vein + 0.32 * midrib
        height = 0.28 * medium + 0.20 * fine + 0.21 * vein + 0.46 * midrib
        rough = (0.79 if kind == "Leaf" else 0.54) + 0.21 * medium
    if kind == "Twig":
        a = u * (21 + variant * 4) + 1.02 * big + 0.38 * medium
        furrow = (0.5 + 0.5 * np.cos(tau * a)) ** 5
        bark = value_noise(np.clip(0.82 * u + 0.08 * big, 0, 1), v * 0.24, 53, seed + 7)
        mult = 0.74 + 0.48 * bark + 0.14 * fine - 0.33 * furrow
        height = 0.65 * bark + 0.20 * fine - 0.27 * furrow
        if variant == 0:
            scars = (0.5 + 0.5 * np.sin(tau * (v * 34 + 0.46 * medium))) ** 10
            mult = mult + 0.31 * big - 0.32 * scars
    if kind == "Grass":
        ribs = (0.5 + 0.5 * np.cos(tau * (u * 7 + 0.08 * big))) ** 2
        midrib = np.exp(-np.abs(u - 0.5) * 26)
        mult = 0.68 + 0.25 * big + 0.13 * ribs + 0.15 * midrib + 0.14 * v + 0.12 * fine
        tip = np.clip((v - 0.77) * 3.2, 0, 0.75)
        base = base + tip[..., None] * (rgb("a18a51") - base)
        height = 0.34 * ribs + 0.22 * midrib + 0.13 * fine
        rough = 0.58 + 0.16 * fine
    if kind == "Stone":
        strata = (0.5 + 0.5 * np.sin(tau * (7 * u + 11 * v + 1.4 * big))) ** 4
        specks = np.maximum(0, fine + 0.3 * grit - 0.91)
        lichen = np.maximum(0, big + medium * 0.58 - 0.97)
        mult = mult + 0.80 * specks - strata * 0.18
        base = base + lichen[..., None] * (rgb("a8a17b") - base)
        height = height + 0.21 * strata + 0.48 * specks

    # Integrate the positive horizon slopes of the height field in eight directions.
    # This exports intrinsic micro-occlusion independently from color and lighting.
    color = np.clip(base * mult[..., None], 0, 1)
    if kind == "Soil":
        soil_litter(color, height, rr)

    # Estimate cavity occlusion from the height field in eight directions.
    padded = np.pad(height, 6, mode="edge")
    horizon = np.zeros_like(height)
    for dx, dy in ((1, 0), (1, 1), (0, 1), (-1, 1), (-1, 0), (-1, -1), (0, -1), (1, -1)):
        slope = np.zeros_like(height)
        for step in (1, 3, 6):
            neighbor_x = 6 + dx * step
            neighbor_y = 6 + dy * step
            sample = padded[neighbor_y:neighbor_y + width, neighbor_x:neighbor_x + width]
            np.maximum(slope, (sample - height) * (1.64 / (step * hypot(dx, dy))), out=slope)
        horizon += slope / np.sqrt(1 + slope * slope)
    ao = np.clip(1 - horizon * 0.11, 0, 1)
    dh_v, dh_u = np.gradient(height)
    normal = np.stack((-2.1 * dh_u, -2.1 * dh_v, np.ones_like(height)), axis=-1)
    normal /= np.linalg.norm(normal, axis=-1, keepdims=True)
    return (color,
            np.stack((ao, np.clip(rough, 0, 1), np.zeros_like(ao)), axis=-1),
            normal * 0.5 + 0.5)


def write_png(path, data):
    """Write an RGB PNG with rows aligned to Blender's bottom-origin UVs."""
    def chunk(tag, contents):
        return struct.pack(">I", len(contents)) + tag + contents + struct.pack(">I", zlib.crc32(tag + contents))

    rows, columns = data.shape[:2]
    packed = b"".join(b"\x00" + row.tobytes() for row in data[::-1])
    payload = chunk(b"IHDR", struct.pack(">IIBBBBB", columns, rows, 8, 2, 0, 0, 0))
    payload += chunk(b"IDAT", zlib.compress(packed, level=5)) + chunk(b"IEND", b"")
    path.write_bytes(b"\x89PNG\r\n\x1a\n" + payload)


def make_atlases(assets, output, seed):
    paths = [output / f"colibri_{name}.png" for name in ("base_color", "orm", "normal")]
    atlas = [np.zeros((ATLAS_SIZE, ATLAS_SIZE, 3), dtype=np.uint8) for _ in paths]
    atlas[1][:] = (255, 215, 0)
    atlas[2][:] = (128, 128, 255)
    surfaces = [("Soil", 0, (0, 0, 4))]
    surfaces.extend((asset.kind, asset.variant, asset.cell) for group in assets.values() for asset in group)
    for slot, (kind, variant, (x, y, tiles)) in enumerate(surfaces):
        size = tiles * TILE
        images = texture_cell(kind, variant, size - 2 * GUTTER, (seed + 72151 * slot) & 0xFFFFFFFF)
        for canvas, pixels in zip(atlas, images, strict=True):
            clamped = np.rint(pixels * 255).astype(np.uint8)
            canvas[y * TILE:y * TILE + size, x * TILE:x * TILE + size] = np.pad(
                clamped, ((GUTTER, GUTTER), (GUTTER, GUTTER), (0, 0)), mode="edge")
    for path, pixels in zip(paths, atlas, strict=True):
        write_png(path, pixels)
    return paths


def ground_height(x, y, phase):
    edge = min(1.0, max(0.0, (0.50 - max(abs(x), abs(y))) * 13))
    waves = 0.0040 * sin(x * 13 + phase) * cos(y * 10 - phase) + 0.0025 * cos(x * 21 - y * 24)
    return smoothstep(edge) * waves


def ground(lod, phase):
    mesh = Geometry()
    resolution = (18, 12, 8)[lod]
    rows = []
    for j in range(resolution + 1):
        v = j / resolution
        row = []
        for i in range(resolution + 1):
            u = i / resolution
            x, y = u - 0.5, v - 0.5
            z = ground_height(x, y, phase)
            row.append(mesh.vertex((x, y, z), (u, v)))
        rows.append(row)
    grid_faces(mesh, rows)
    return mesh


def distribution_field(x, y, centers):
    return min(1.0, sum(exp(-((x - cx) ** 2 + (y - cy) ** 2) / (2 * spread**2)) * strength
                        for cx, cy, spread, strength in centers))


def compose(assets, seed, index):
    """Sample one deterministic metre tile with interacting habitat fields."""
    rng = Random(seed + (index + 1) * 312193)
    phase = rng.uniform(0, tau)
    richness = rng.uniform(0.86, 1.18)
    habitat = index % 5
    moss_bias, litter_bias, growth_bias, stone_bias = (
        (1.22, 0.92, 0.85, 0.8), (0.72, 1.23, 0.68, 0.95),
        (0.92, 0.89, 1.43, 0.73), (0.89, 0.95, 0.78, 1.60), (1.01, 1.05, 0.99, 0.96),
    )[habitat]

    def clusters(count, spread):
        return [(rng.uniform(-0.45, 0.45), rng.uniform(-0.45, 0.45), rng.uniform(*spread),
                 rng.uniform(0.49, 0.91)) for _ in range(count)]

    damp = clusters(rng.randint(3, 5), (0.085, 0.17))
    litter = clusters(rng.randint(3, 6), (0.076, 0.131))
    growth = clusters(rng.randint(2, 4), (0.083, 0.178))
    gravel = clusters(3, (0.057, 0.130))
    groups = {}
    plants = []
    targets = {"Stone": 15 * stone_bias, "Moss": 38 * moss_bias, "Twig": 14 * litter_bias,
               "Leaf": 104 * litter_bias, "Grass": 14 * growth_bias, "Plant": 6 * growth_bias}
    spacing = {"Moss": 0.040, "Leaf": 0.027, "Twig": 0.082, "Grass": 0.066,
               "Stone": 0.042, "Plant": 0.085}
    for kind, density in targets.items():
        selected = groups[kind] = []
        choices = assets[kind]
        dominant = rng.sample(choices, max(2, len(choices) * 2 // 3))
        count = round(density * richness)
        for _ in range(count * 85):
            if len(selected) >= count:
                break
            asset = rng.choice(dominant if rng.random() < 0.87 else choices)
            size = rng.uniform(0.62, 1.28) * rng.uniform(0.81, 1.19)
            squish = rng.uniform(0.79, 1.19)
            edge = asset.radius * size * max(1, squish) + 0.004
            x, y = rng.uniform(-0.5 + edge, 0.5 - edge), rng.uniform(-0.5 + edge, 0.5 - edge)
            wet = distribution_field(x, y, damp)
            pile = distribution_field(x, y, litter)
            green = distribution_field(x, y, growth)
            rock = distribution_field(x, y, gravel)
            weights = {
                "Moss": 0.033 + 0.87 * wet**1.55,
                "Leaf": 0.102 + 0.58 * pile**1.3 + 0.15 * wet * pile,
                "Twig": 0.09 + 0.65 * pile**1.65,
                "Grass": 0.066 + 0.47 * green**1.3 + 0.23 * wet,
                "Stone": 0.083 + 0.74 * rock**1.9,
                "Plant": 0.045 + 0.69 * (green * (0.4 + wet)) ** 1.42,
            }
            if rng.random() > weights[kind]:
                continue
            clearance = spacing[kind] * size
            if any(hypot(x - p.position[0], y - p.position[1]) < clearance for p in selected):
                continue
            if kind in {"Grass", "Plant"} and any(hypot(x - p.position[0], y - p.position[1]) < 0.056 for p in plants):
                continue
            z = ground_height(x, y, phase)
            if kind in {"Twig", "Leaf", "Plant", "Grass"}:
                for p in groups["Moss"]:
                    dx, dy = x - p.position[0], y - p.position[1]
                    distance = hypot(dx, dy) / (0.61 * p.asset.radius * p.scale[0])
                    if distance < 1:
                        depth = max(z0 for _, _, z0 in p.asset.meshes[0].vertices)
                        z = max(z, p.position[2] + depth * p.scale[2] * (1 - distance**1.65) * 0.82)
            angle = rng.uniform(0, tau)
            if kind in {"Twig", "Leaf"} and rng.random() < 0.31:
                angle = phase + rng.gauss(0, 0.42) + (pi if rng.random() < 0.5 else 0)
            brightness = rng.uniform(0.70, 1.0) * (1 - wet * 0.11)
            temperature = rng.uniform(-0.13, 0.13)
            tint = (brightness * (1 + temperature), brightness, brightness * (1 - temperature))
            p = Placement(asset, (x, y, z), angle, (size, size * squish, size * rng.uniform(0.81, 1.23)), tint)
            selected.append(p)
            if kind in {"Grass", "Plant"}:
                plants.append(p)
    return phase, groups


def patch_geometry(lod, phase, groups):
    geometry = Geometry()
    # Increasing LOD retains the same large elements and keeps their UV and tint.
    retention = {
        "Stone": (1.0, 0.87, 0.70), "Moss": (1.0, 0.96, 0.83), "Twig": (1.0, 0.87, 0.65),
        "Leaf": (1.0, 0.83, 0.56), "Grass": (1.0, 0.94, 0.76), "Plant": (1.0, 1.0, 0.86),
    }
    geometry.append(ground(lod, phase), (0, 0, 0), 0, (1, 1, 1), (1, 1, 1), (0, 0, 4))
    for kind, placements in groups.items():
        ordered = sorted(placements, key=lambda p: p.asset.radius * p.scale[0], reverse=True)
        for p in ordered[:round(len(ordered) * retention[kind][lod])]:
            geometry.append(p.asset.meshes[lod], p.position, p.angle, p.scale, p.tint, p.asset.cell)
    return geometry


def surface_material(paths):
    material = bpy.data.materials.new("Colibri Forest Floor Atlas")
    material.use_nodes = True
    material.use_backface_culling = False
    material.diffuse_color = (0.17, 0.12, 0.066, 1)
    nodes = material.node_tree.nodes
    links = material.node_tree.links
    bsdf = next(node for node in nodes if node.type == "BSDF_PRINCIPLED")
    bsdf.location = (370, 140)
    bsdf.inputs["Metallic"].default_value = 0
    inputs = []
    for i, path in enumerate(paths):
        image = bpy.data.images.load(str(path), check_existing=False)
        image.colorspace_settings.name = "sRGB" if i == 0 else "Non-Color"
        image.pack()
        node = nodes.new("ShaderNodeTexImage")
        node.image = image
        node.label = ("Base color", "Occlusion · roughness · metallic", "Tangent-space normal")[i]
        node.location = (-650, 420 - i * 320)
        node.extension = "EXTEND"
        inputs.append(node)
    albedo, orm, normal = inputs
    tint = nodes.new("ShaderNodeVertexColor")
    tint.layer_name = "Tint"
    tint.location = (-650, 650)
    multiply = nodes.new("ShaderNodeMix")
    multiply.data_type = "RGBA"
    multiply.blend_type = "MULTIPLY"
    multiply.inputs[0].default_value = 1
    multiply.location = (-110, 465)
    links.new(albedo.outputs["Color"], multiply.inputs[6])
    links.new(tint.outputs["Color"], multiply.inputs[7])
    links.new(multiply.outputs[2], bsdf.inputs["Base Color"])
    split = nodes.new("ShaderNodeSeparateColor")
    split.location = (-365, 118)
    links.new(orm.outputs["Color"], split.inputs["Color"])
    links.new(split.outputs["Green"], bsdf.inputs["Roughness"])
    links.new(split.outputs["Blue"], bsdf.inputs["Metallic"])

    # This node interface is Blender's standard glTF occlusion hook.
    settings = bpy.data.node_groups.new("glTF Material Output", "ShaderNodeTree")
    settings.interface.new_socket(name="Occlusion", in_out="INPUT", socket_type="NodeSocketFloat")
    occlusion = nodes.new("ShaderNodeGroup")
    occlusion.node_tree = settings
    occlusion.location = (128, -90)
    links.new(split.outputs["Red"], occlusion.inputs["Occlusion"])
    normal_map = nodes.new("ShaderNodeNormalMap")
    normal_map.location = (-110, -230)
    normal_map.inputs["Strength"].default_value = 0.72
    links.new(normal.outputs["Color"], normal_map.inputs["Color"])
    links.new(normal_map.outputs["Normal"], bsdf.inputs["Normal"])
    return material


def ambient_occlusion(mesh, geometry, rays):
    """Trace cosine-weighted finite-radius hemisphere visibility into a mesh attribute."""
    bvh = BVHTree.FromPolygons(geometry.vertices, geometry.faces)
    up = Vector((0, 0, 1))
    across = Vector((1, 0, 0))
    vertex_ao = array("f")
    directions = []
    for i in range(rays):
        r = sqrt((i + 0.5) / rays)
        angle = i * 2.39996323
        directions.append((cos(angle) * r, sin(angle) * r, sqrt(1 - r * r)))
    for vertex in mesh.vertices:
        normal = vertex.normal
        if normal.length_squared < 0.01:
            normal = up
        tangent = normal.cross(up if abs(normal.z) < 0.95 else across).normalized()
        binormal = normal.cross(tangent)
        start = vertex.co + normal * 0.0019
        blocked = 0.0
        for x, y, z in directions:
            ray = tangent * x + binormal * y + normal * z
            _, _, _, distance = bvh.ray_cast(start, ray, 0.12)
            if distance is not None:
                blocked += (1 - distance / 0.12) ** 0.8
        vertex_ao.append(max(0.0, 1 - blocked / rays))
    attr = mesh.attributes.new("_AO", "FLOAT", "POINT")
    attr.data.foreach_set("value", vertex_ao)
    return min(vertex_ao), sum(vertex_ao) / len(vertex_ao)


def mesh_object(name, geometry, material, collection, rays, flat=False):
    mesh = bpy.data.meshes.new(name)
    mesh.from_pydata(geometry.vertices, [], geometry.faces)
    mesh.update()
    mesh.materials.append(material)
    mesh.polygons.foreach_set("use_smooth", [not flat] * len(mesh.polygons))
    uv = mesh.uv_layers.new(name="Atlas")
    indices = np.empty(len(mesh.loops), dtype=np.int32)
    mesh.loops.foreach_get("vertex_index", indices)
    uv.uv.foreach_set("vector", np.asarray(geometry.uv, dtype=np.float32)[indices].ravel())
    colors = mesh.color_attributes.new(name="Tint", type="FLOAT_COLOR", domain="POINT")
    color_values = np.ones((len(mesh.vertices), 4), dtype=np.float32)
    color_values[:, :3] = geometry.tint
    colors.data.foreach_set("color", color_values.ravel())
    mesh.color_attributes.active_color = colors
    ao_min, ao_mean = ambient_occlusion(mesh, geometry, rays)
    obj = bpy.data.objects.new(name, mesh)
    collection.objects.link(obj)
    mesh.calc_loop_triangles()
    obj["triangles"] = len(mesh.loop_triangles)
    obj["ao_min"] = round(ao_min, 4)
    obj["ao_mean"] = round(ao_mean, 4)
    return obj


def child_collection(parent, name):
    collection = bpy.data.collections.new(name)
    parent.children.link(collection)
    return collection


def collection_objects(collection):
    return sorted(collection.objects, key=lambda obj: obj.name)


def add_camera(scene, name, target, offset, scale):
    camera = bpy.data.cameras.new(name)
    camera.type = "ORTHO"
    camera.ortho_scale = scale
    camera.lens = 42
    obj = bpy.data.objects.new(name, camera)
    scene.collection.objects.link(obj)
    obj.location = Vector(target) + Vector(offset)
    obj.rotation_euler = (Vector(target) - obj.location).to_track_quat("-Z", "Y").to_euler()
    return obj


def area_light(scene, name, position, target, power, size, color):
    light = bpy.data.lights.new(name, "AREA")
    light.energy = power
    light.shape = "DISK"
    light.size = size
    light.color = color
    obj = bpy.data.objects.new(name, light)
    scene.collection.objects.link(obj)
    obj.location = position
    obj.rotation_euler = (Vector(target) - obj.location).to_track_quat("-Z", "Y").to_euler()


def configure_preview(scene, target):
    scene.unit_settings.system = "METRIC"
    scene.render.engine = "CYCLES"
    scene.cycles.samples = 20
    scene.cycles.use_denoising = True
    scene.render.threads_mode = "FIXED"
    scene.render.threads = 8
    scene.render.resolution_percentage = 100
    scene.render.image_settings.file_format = "PNG"
    scene.render.image_settings.color_mode = "RGB"
    scene.view_settings.view_transform = "AgX"
    scene.world = bpy.data.worlds.new(scene.name + " Studio")
    scene.world.use_nodes = True
    background = next(n for n in scene.world.node_tree.nodes if n.type == "BACKGROUND")
    background.inputs["Color"].default_value = (0.50, 0.54, 0.60, 1)
    background.inputs["Strength"].default_value = 0.46
    x, y, z = target
    area_light(scene, "Large softbox", (x - 3.2, y - 2.5, z + 4.8), target, 830, 5.2, (1.0, 0.88, 0.72))
    area_light(scene, "Sky fill", (x + 2.5, y + 3.0, z + 3.3), target, 350, 4.2, (0.78, 0.88, 1.0))
    window = bpy.context.window
    if window and window.scene == scene:
        for area in window.screen.areas:
            if area.type == "VIEW_3D":
                space = area.spaces.active
                space.clip_end = 70
                space.region_3d.view_distance = 7.6
                space.region_3d.view_location = target
                space.region_3d.view_rotation = Quaternion((1, 0, 0), 0.36)
                space.region_3d.view_perspective = "ORTHO"
                space.shading.color_type = "TEXTURE"


def prepare(output, seed=DEFAULT_SEED):
    """Build scenes, the shared atlas material and 114 local asset templates."""
    output = Path(output).resolve()
    output.mkdir(parents=True, exist_ok=True)
    if bpy.data.scenes.get("Colibri Patches"):
        raise ValueError("A Colibri Patches scene already exists. Open a fresh file for a new build.")
    assets = library(seed)
    material = surface_material(make_atlases(assets, output, seed))
    scene = bpy.data.scenes.new("Colibri Patches")
    scene["colibri_seed"] = seed
    root = child_collection(scene.collection, COLLECTION)
    lods = [child_collection(root, f"Patch LOD {i}") for i in range(3)]
    for level in lods[1:]:
        level.hide_render = True
        level.hide_viewport = True

    asset_scene = bpy.data.scenes.new("Colibri Source Library")
    asset_root = child_collection(asset_scene.collection, "Source Assets")
    families = [child_collection(asset_root, kind) for kind in assets]
    for row, (family, group) in enumerate(zip(families, assets.values(), strict=True)):
        for lod in range(3):
            display = child_collection(family, f"{family.name} LOD {lod}")
            display.hide_render = display.hide_viewport = lod != 0
            for index, asset in enumerate(group):
                g = Geometry()
                g.append(asset.meshes[lod], (0, 0, 0), 0, (1, 1, 1), (1, 1, 1), asset.cell)
                obj = mesh_object(f"{asset.name} L{lod}", g, material, display, 10, flat=asset.kind == "Stone")
                obj.location = ((index - (len(group) - 1) / 2) * 0.34, (2.5 - row) * 0.34, 0)
                obj["lod"] = lod
                obj["asset_id"] = f"{asset.kind.lower()}_{asset.variant + 1:02d}"
                obj["category"] = asset.kind
                if lod == 0:
                    obj.asset_mark()
                    obj.asset_data.description = f"{asset.kind} · {LABELS[asset.kind][asset.variant]} · origin at ground"
    configure_preview(asset_scene, (0, 0, 0))
    asset_scene.camera = add_camera(asset_scene, "Source library camera", (0, 0, 0), (0, -2.6, 5), 3.58)
    asset_scene.render.resolution_x = 1640
    asset_scene.render.resolution_y = 1120
    if bpy.context.window:
        bpy.context.window.scene = scene
    configure_preview(scene, (0, 0, 0))
    scene.camera = add_camera(scene, "Patch contact sheet", (0, 0, 0), (0, -2.2, 8.6), 5.66)
    scene.render.resolution_x = 1750
    scene.render.resolution_y = 1430
    return {"output": output, "seed": seed, "scene": scene, "assets": assets, "lods": lods, "material": material}


def add_patches(state, start=0, stop=PATCH_COUNT):
    """Compile a range of patch indices into all three LOD collections."""
    assets, seed, lods, material = (state[key] for key in ("assets", "seed", "lods", "material"))
    for index in range(start, stop):
        patch_id = f"colibri_patch_{index + 1:02d}"
        phase, groups = compose(assets, seed, index)
        for lod, collection in enumerate(lods):
            geometry = patch_geometry(lod, phase, groups)
            name = f"{patch_id}_lod{lod}"
            if collection.objects.get(name):
                raise ValueError(f"{name} already exists in this build")
            obj = mesh_object(name, geometry, material, collection, (14, 12, 10)[lod])
            obj.location = ((index % 5 - 2) * 1.10, (1.5 - index // 5) * 1.10, 0)
            obj["patch_id"] = patch_id
            obj["lod"] = lod
            obj["seed"] = seed + (index + 1) * 312193
            obj["nominal_width_m"] = 1.0
            if lod == 0:
                obj["placements"] = {kind: len(placements) for kind, placements in groups.items()}
        print(f"Compiled {patch_id}", flush=True)


def save_source(state):
    """Save a packed Blender source file with all template meshes."""
    path = state["output"] / "colibri_surface_library.blend"
    window = bpy.context.window
    if window:
        window.scene = state["scene"]
    preferences = bpy.context.preferences.filepaths
    previous_version = preferences.save_version
    try:
        preferences.save_version = 0
        bpy.ops.wm.save_as_mainfile(filepath=str(path), compress=True)
    finally:
        preferences.save_version = previous_version
    return path


def render_preview(output, detail_patch=None, source=False, lod=0):
    """Render a gallery, one patch or the source variants with neutral studio lighting."""
    output = Path(output).resolve()
    scene = bpy.data.scenes["Colibri Source Library" if source else "Colibri Patches"]
    collection = bpy.data.collections[f"Patch LOD {lod}"]
    levels = [bpy.data.collections[f"Patch LOD {i}"] for i in range(3)]
    previous_hidden = [(level.hide_render, level.hide_viewport) for level in levels]
    previous_camera = scene.camera
    previous_size = scene.render.resolution_x, scene.render.resolution_y
    previous_path = scene.render.filepath
    camera = None
    object_visibility = []
    if source:
        filename = "source_variants.png"
    else:
        for i, level in enumerate(levels):
            level.hide_render = level.hide_viewport = i != lod
        filename = f"patches_lod{lod}.png"
    if detail_patch:
        obj = collection.objects[f"colibri_patch_{detail_patch:02d}_lod{lod}"]
        object_visibility = [(neighbor, neighbor.hide_render) for neighbor in collection.objects if neighbor != obj]
        for neighbor, _ in object_visibility:
            neighbor.hide_render = True
        camera = add_camera(scene, "Detail camera", tuple(obj.location), (0.24, -1.11, 0.87), 1.49)
        scene.camera = camera
        scene.render.resolution_x = 1180
        scene.render.resolution_y = 960
        filename = f"patch_{detail_patch:02d}_detail_lod{lod}.png"
    try:
        path = output / filename
        scene.render.filepath = str(path)
        bpy.ops.render.render(write_still=True, scene=scene.name)
    finally:
        scene.camera = previous_camera
        scene.render.resolution_x, scene.render.resolution_y = previous_size
        scene.render.filepath = previous_path
        for level, (hide_render, hide_viewport) in zip(levels, previous_hidden, strict=True):
            level.hide_render, level.hide_viewport = hide_render, hide_viewport
        for obj, hide_render in object_visibility:
            obj.hide_render = hide_render
        if camera:
            camera_data = camera.data
            bpy.data.objects.remove(camera, do_unlink=True)
            bpy.data.cameras.remove(camera_data)
    return path


def export_packs(output, patch=None, lod=None):
    """Export one opaque combined mesh per patch and LOD as shared-atlas GLB packs."""
    output = Path(output).resolve()
    output.mkdir(parents=True, exist_ok=True)
    scene = bpy.data.scenes["Colibri Patches"]
    window = bpy.context.window
    previous_scene = window.scene
    window.scene = scene
    paths = []
    try:
        for level in range(3) if lod is None else (lod,):
            collection = bpy.data.collections[f"Patch LOD {level}"]
            source = collection_objects(collection)
            if patch is not None:
                source = [obj for obj in source if obj["patch_id"] == f"colibri_patch_{patch:02d}"]
                if not source:
                    raise ValueError(f"Unknown patch {patch:02d}")
            # Triangulate branch caps so MikkTSpace can produce export tangents.
            # Work on linked duplicates so the library keeps its editable polygons.
            export = child_collection(scene.collection, "Colibri Export")
            try:
                for obj in source:
                    duplicate = obj.copy()
                    duplicate.name = obj.name + "_export"
                    duplicate.location = obj.location if patch is None else (0, 0, 0)
                    export.objects.link(duplicate)
                    triangulate = duplicate.modifiers.new(name="Triangulate branch caps", type="TRIANGULATE")
                    triangulate.min_vertices = 5
                bpy.context.view_layer.update()
                filename = f"colibri_patches_lod{level}" if patch is None else f"colibri_patch_{patch:02d}_lod{level}"
                path = output / f"{filename}.glb"
                result = bpy.ops.export_scene.gltf(
                    filepath=str(path), export_format="GLB",
                    use_active_collection_with_nested=False, collection=export.name,
                    use_active_scene=True, export_materials="EXPORT", export_extras=True,
                    export_attributes=True, export_vertex_color="ACTIVE",
                    export_apply=True,
                    export_texcoords=True, export_normals=True, export_tangents=True,
                    export_animations=False, export_cameras=False, export_lights=False)
                if "FINISHED" not in result:
                    raise RuntimeError(f"Export failed for {path}")
                paths.append(path)
            finally:
                for obj in list(export.objects):
                    bpy.data.objects.remove(obj, do_unlink=True)
                bpy.data.collections.remove(export)
    finally:
        window.scene = previous_scene
    if patch is None and lod is None:
        write_manifest(scene, output, paths)
    return paths


def write_manifest(scene, output, paths):
    data = {"seed": scene["colibri_seed"], "unit": "metre", "up_axis_gltf": "Y", "patch_width": 1.0,
            "atlas_size": [ATLAS_SIZE, ATLAS_SIZE], "gpu_instance_key": ["patch_id", "lod"],
            "ao_attribute": "_AO", "ao_texture_channel": "ORM.R",
            "material_alpha_mode": "OPAQUE", "lod_packs": [path.name for path in paths], "patches": []}
    by_lod = [collection_objects(bpy.data.collections[f"Patch LOD {i}"]) for i in range(3)]
    for levels in zip(*by_lod, strict=True):
        patch = levels[0]
        data["patches"].append({"patch_id": patch["patch_id"], "seed": patch["seed"],
                                "placements": patch["placements"].to_dict(),
                                "lods": [{"level": obj["lod"], "mesh": obj.data.name, "triangles": obj["triangles"],
                                          "vertices": len(obj.data.vertices), "ao_min": obj["ao_min"],
                                          "ao_mean": obj["ao_mean"]} for obj in levels]})
    (output / "colibri_manifest.json").write_text(json.dumps(data, indent=2) + "\n", encoding="utf-8")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=Path("target/colibri-surface"))
    parser.add_argument("--seed", type=int, default=DEFAULT_SEED)
    parser.add_argument("--export", action="store_true", help="Export all packs from the open .blend")
    parser.add_argument("--patch", type=int, choices=range(1, PATCH_COUNT + 1), metavar="N",
                        help="Export just one composition at the origin")
    parser.add_argument("--lod", type=int, choices=range(3), help="Preview or export just one LOD")
    parser.add_argument("--preview", choices=("gallery", "sources", "detail"),
                        help="Render a preview from the open .blend")
    args = parser.parse_args(sys.argv[sys.argv.index("--") + 1:] if "--" in sys.argv else [])
    args.output.mkdir(parents=True, exist_ok=True)
    if args.export:
        export_packs(args.output, patch=args.patch, lod=args.lod)
    elif args.preview:
        render_preview(args.output, detail_patch=(args.patch or 1) if args.preview == "detail" else None,
                       source=args.preview == "sources", lod=args.lod or 0)
    else:
        state = prepare(args.output, args.seed)
        add_patches(state)
        save_source(state)


if __name__ == "__main__":
    main()
