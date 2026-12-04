"""Deterministic Colibri moss-field and placement descriptions, without Blender meshes."""

from dataclasses import dataclass
from math import tau

import numpy as np


SIZE = 5.0
PROFILES = (30, 60, 90, 98)
MOSS_GRID = 264
DEFAULT_SEED = 238061
KINDS = ("leaf", "fragment", "twig", "stone")
VARIANT_COUNTS = (10, 10, 6, 4)
MOSS_VARIANTS = 12
# Conservative half-width and half-length of an intact litter leaf in metres.
LEAF_FOOTPRINTS = ((0.026, 0.052), (0.030, 0.048), (0.033, 0.038), (0.032, 0.061),
                   (0.027, 0.036), (0.044, 0.053), (0.037, 0.046), (0.023, 0.063),
                   (0.014, 0.055), (0.041, 0.057))

# Fixed-width, little-endian records can be uploaded directly or consumed offline.
SHOOT_DTYPE = np.dtype([
    ("position", "<f4", (3,)), ("heading", "<f4"), ("scale", "<f4"),
    ("vigor", "<f4"), ("rank", "<f4"), ("variant", "<u4"),
])
LITTER_DTYPE = np.dtype([
    ("position", "<f4", (3,)), ("heading", "<f4"), ("scale", "<f4", (3,)),
    ("tint", "<f4", (3,)), ("rank", "<f4"), ("kind", "<u4"), ("variant", "<u4"),
])


def saturate(value):
    return np.clip(value, 0, 1)


def ease(value):
    t = saturate(value)
    return t * t * (3 - 2 * t)


def grid_hash(x, y, seed):
    """Stateless, signed-grid hash with defined 32-bit wraparound."""
    x = np.asarray(x).astype(np.uint32)
    y = np.asarray(y).astype(np.uint32)
    key = np.multiply(x, np.uint32(0x9E3779B1)) ^ np.multiply(y, np.uint32(0x85EBCA77)) ^ np.uint32(seed & 0xFFFFFFFF)
    key = np.multiply(key ^ (key >> np.uint32(16)), np.uint32(0x7FEB352D))
    key = np.multiply(key ^ (key >> np.uint32(15)), np.uint32(0x846CA68B))
    return ((key ^ (key >> np.uint32(16))) >> np.uint32(8)).astype(np.float32) * np.float32(1 / 16777216)


def noise(x, y, frequency, seed):
    """Interpolate signed-grid noise in metre coordinates."""
    u, v = np.asarray(x, dtype=np.float32) * frequency, np.asarray(y, dtype=np.float32) * frequency
    i, j = np.floor(u).astype(np.int32), np.floor(v).astype(np.int32)
    u, v = ease(u - i), ease(v - j)
    lo = grid_hash(i, j, seed) * (1 - u) + grid_hash(i + 1, j, seed) * u
    hi = grid_hash(i, j + 1, seed) * (1 - u) + grid_hash(i + 1, j + 1, seed) * u
    return (lo * (1 - v) + hi * v).astype(np.float32)


def growth(x, y, seed):
    """Correlated humidity and colonization field with no tile or centre falloff."""
    warp_x = x + 0.65 * (noise(x, y, 0.95, seed + 31) - 0.5)
    warp_y = y + 0.61 * (noise(x, y, 1.08, seed + 57) - 0.5)
    main = noise(warp_x, warp_y, 1.13, seed + 83)
    channels = noise(warp_x + 0.28 * warp_y, warp_y, 2.45, seed + 191)
    fray = noise(x, y, 9.9, seed + 101)
    fine = noise(x, y, 24.0, seed + 107)
    return 0.55 * main + 0.27 * channels + 0.13 * fray + 0.05 * fine


def terrain_base(x, y, seed):
    """Global undulations, decaying-root ridges, and centimetre-scale hummocks."""
    broad = noise(x, y, 0.69, seed + 401) - 0.5
    hummocks = noise(x, y, 2.7, seed + 403) - 0.5
    grit = noise(x, y, 10.1, seed + 407) - 0.5
    groove = np.sin(x * 2.6 + y * 1.8 + 4.2 * noise(x, y, 0.92, seed + 409))
    root = np.exp(-17.0 * groove * groove) * (noise(x, y, 1.6, seed + 419) ** 2)
    return (0.087 * broad + 0.038 * hummocks + 0.014 * grit + 0.035 * root).astype(np.float32)


@dataclass(frozen=True)
class Field:
    """Versioned scalar field shared by grid, atlas, shoot, and litter generation."""

    seed: int
    threshold: float

    def coverage(self, x, y):
        return ease((growth(x, y, self.seed) - self.threshold + 0.048) / 0.096)

    def canopy_depth(self, x, y):
        mound = noise(x, y, 6.7, self.seed + 433)
        tips = noise(x, y, 21, self.seed + 439)
        return self.coverage(x, y) * (0.008 + 0.016 * mound**1.25 + 0.006 * tips)

    def height(self, x, y):
        return terrain_base(x, y, self.seed) + self.canopy_depth(x, y)


@dataclass(frozen=True)
class ShootRecipe:
    """Dimensions and phyllotaxis of a moss morphotype in metres and radians."""

    height: float
    lean: float
    azimuth_step: float
    leaf_length: float
    leaf_width: float
    leaves: int
    palette: int
    basal_span: float
    basal_leaves: int
    habit: str


def shoot_recipes(seed):
    """Generate compact morphotype parameters independently of any tessellation."""
    rng = np.random.default_rng((seed + 11939) & 0xFFFFFFFF)
    recipes = []
    for i in range(MOSS_VARIANTS):
        upright = i < 7
        recipes.append(ShootRecipe(
            height=float(rng.uniform(0.012, 0.023) if upright else rng.uniform(0.0065, 0.012)),
            lean=float(rng.uniform(0.0015, 0.009) if upright else rng.uniform(0.009, 0.018)),
            azimuth_step=float(rng.uniform(2.22, 2.53) if upright else rng.uniform(2.89, 3.34)),
            leaf_length=float(rng.uniform(0.0039, 0.0071) if upright else rng.uniform(0.0055, 0.0112)),
            leaf_width=float(rng.uniform(0.00082, 0.00136) if upright else rng.uniform(0.00104, 0.00165)),
            leaves=int(rng.integers(5, 8)),
            palette=i % 6,
            basal_span=float(rng.uniform(0.013, 0.019) if upright else rng.uniform(0.015, 0.023)),
            basal_leaves=int(rng.integers(6, 9)),
            habit="cushion" if upright else "creeping",
        ))
    return tuple(recipes)


@dataclass
class SurfaceDescription:
    """A continuous field plus packed stem and litter placements for one coverage profile."""

    profile: int
    measured_coverage: float
    field: Field
    shoots: np.ndarray
    litter: np.ndarray


def grid_centers(count):
    axis = (np.arange(count, dtype=np.float32) + 0.5) * np.float32(SIZE / count) - SIZE * 0.5
    return np.meshgrid(axis, axis)


def shoots_for(field):
    """Sample a jittered lattice and thin it by spatially correlated growth."""
    rng = np.random.default_rng((field.seed + 25129) & 0xFFFFFFFF)
    x, y = grid_centers(MOSS_GRID)
    spacing = SIZE / MOSS_GRID
    x += rng.uniform(-0.49, 0.49, x.shape).astype(np.float32) * spacing
    y += rng.uniform(-0.49, 0.49, y.shape).astype(np.float32) * spacing
    depth = field.coverage(x, y)
    canopy = noise(x, y, 9.1, field.seed + 821)
    proximity = noise(x, y, 22, field.seed + 827)
    density = np.minimum(1, depth**1.3 * (0.49 + 0.55 * canopy + 0.22 * proximity))
    edge_distance = SIZE * 0.5 - np.maximum(np.abs(x), np.abs(y))
    present = (rng.random(x.shape) < density) & (edge_distance > 0.044)
    record = np.empty(x.shape, dtype=SHOOT_DTYPE)
    record["position"][..., 0] = x
    record["position"][..., 1] = y
    record["position"][..., 2] = field.height(x, y) - 0.0025
    record["heading"] = rng.uniform(0, tau, x.shape)
    record["scale"] = np.clip(rng.lognormal(-0.03, 0.26, x.shape), 0.46, 1.58) * (0.53 + 0.47 * depth)
    record["vigor"] = saturate(0.57 * canopy + 0.23 * proximity + 0.40 * rng.random(x.shape))
    record["rank"] = rng.random(x.shape)
    variant = rng.integers(0, 7, x.shape)
    spreading = rng.random(x.shape) < (0.25 + canopy * 0.34)
    variant[spreading] = rng.integers(7, MOSS_VARIANTS, np.count_nonzero(spreading))
    record["variant"] = variant
    return record[present]


def litter_for(field):
    """Scatter a continuous litter field with smaller fragments and layered deposits."""
    rng = np.random.default_rng((field.seed + 49217) & 0xFFFFFFFF)
    groups = []
    for kind, density in enumerate((48, 109, 10, 6)):
        count = round(density * SIZE**2)
        d = np.empty(count, dtype=LITTER_DTYPE)
        margin = (0.095, 0.027, 0.156, 0.050)[kind]
        x, y = rng.uniform(-SIZE * 0.5 + margin, SIZE * 0.5 - margin, (2, count)).astype(np.float32)
        d["position"][:, 0] = x
        d["position"][:, 1] = y
        pile = 0.70 * noise(x, y, 2.0, field.seed + 503) + 0.30 * noise(x, y, 7.7, field.seed + 509)
        moisture = field.coverage(x, y)
        deposition = rng.random(count)
        acceptance = (0.15 + 0.97 * pile**2.0) * (1 - (0.67, 0.46, 0.29, 0.52)[kind] * moisture)
        is_layered = (rng.random(count) < 0.30) & (pile > 0.52)
        lift = 0.0015 + is_layered * rng.uniform(0.0010, 0.0080, count)
        d["position"][:, 2] = field.height(x, y) + lift
        d["heading"] = rng.uniform(0, tau, count)
        breeze = rng.random(count) < 0.30
        d["heading"][breeze] = rng.normal(0.83, 0.42, np.count_nonzero(breeze))
        low, high = ((0.40, 0.88), (0.12, 0.40), (0.33, 0.93), (0.28, 0.75))[kind]
        size = rng.uniform(low, high, count)
        d["scale"] = size[:, None] * rng.uniform(0.78, 1.13, (count, 3))
        d["scale"][:, 2] *= (0.48, 0.34, 0.91, 0.86)[kind]
        value = rng.uniform(0.58, 0.97, count) * (1 - 0.16 * moisture)
        temperature = rng.uniform(-0.04, 0.12, count)
        d["tint"] = np.column_stack((value * (1 + temperature), value * 0.94, value * (1 - temperature)))
        d["kind"] = kind
        d["variant"] = rng.integers(0, VARIANT_COUNTS[kind], count)
        d["rank"] = rng.random(count)
        groups.append(d[deposition < acceptance])
    return np.concatenate(groups)


def exposed_shoots(shoots, litter):
    """Keep tall stems from passing through intact leaves deposited on top."""
    x, y = shoots["position"][:, :2].T
    available = np.ones(len(shoots), dtype=np.bool_)
    for leaf in litter[litter["kind"] == 0]:
        px, py = leaf["position"][:2]
        rx, ry = LEAF_FOOTPRINTS[leaf["variant"]]
        rx = rx * leaf["scale"][0] + 0.004
        ry = ry * leaf["scale"][1] + 0.004
        dx, dy = x - px, y - py
        nearby = np.flatnonzero(available & (np.abs(dx) < max(rx, ry)) & (np.abs(dy) < max(rx, ry)))
        a = leaf["heading"]
        ca, sa = np.cos(a), np.sin(a)
        u = (dx[nearby] * ca + dy[nearby] * sa) / rx
        v = (dy[nearby] * ca - dx[nearby] * sa) / ry
        available[nearby[u*u + v*v < 1]] = False
    return shoots[available]


def describe(seed=DEFAULT_SEED):
    """Generate four controls over the same field and independent of mesh LOD."""
    x, y = grid_centers(512)
    population = growth(x, y, seed)
    result = []
    for coverage in PROFILES:
        threshold = float(np.quantile(population, 1 - coverage / 100))
        field = Field(seed, threshold)
        measured = float(np.mean(population >= threshold))
        litter = litter_for(field)
        shoots = exposed_shoots(shoots_for(field), litter)
        result.append(SurfaceDescription(coverage, measured, field, shoots, litter))
    return result
