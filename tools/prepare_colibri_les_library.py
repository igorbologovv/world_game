#!/usr/bin/env python3
"""Extract a library of individual cumulus clouds from UCLA-LES snapshots.

Every six-connected liquid component of the selected snapshots becomes one
shape. The LES domain is horizontally periodic, so components that cross a
domain edge are reassembled. Shapes are converted to visible extinction
(geometric optics, as in prepare_colibri_les.py), resampled to uniform 25 m
layers and packed into one R8 atlas with a per-shape extinction scale.

Output (committed, CC BY 4.0): assets/clouds/les_cumulus_library.bin and
les_cumulus_library.json. Raw snapshots are cached under target/.

File layout, little-endian:
  header  8s magic "COLLIB01", u32 shape count, u32 atlas x, y, z,
          f32 horizontal voxel size (m), f32 vertical voxel size (m),
          f32 reference cloud base of the LES field (m)
  shapes  count records of 12 x 32-bit values:
          u32 atlas origin x, y, z; u32 size x, y, z (texels, incl. 1 empty
          border texel); f32 peak extinction (1/m, value of texel 255);
          f32 equivalent diameter (m, from projected area); f32 liquid depth (m);
          f32 base altitude above the reference base (m); f32 projected area
          (m^2); f32 mean vertical optical depth over the projected area
  payload atlas x*y*z bytes, x fastest, then y, then z
"""

import argparse
import json
import math
from pathlib import Path
import struct
import sys

import h5py
import numpy as np
from scipy import ndimage

sys.path.insert(0, str(Path(__file__).resolve().parent))
from prepare_colibri_les import (  # noqa: E402
    ATTRIBUTION, DOI, LICENSE, MIB, URL, HttpRanges, edges, snapshot_range,
)

MAGIC = b"COLLIB01"
SPACING = 25.0
ATLAS_XY = 256
OCTAVES = [(50.0, 100.0), (100.0, 200.0), (200.0, 400.0), (400.0, 800.0), (800.0, 1600.0),
           (1600.0, 6400.0)]


def load_snapshot(index, cache, transfer, file):
    path = cache / f"l_{index:04d}.npy"
    if path.exists():
        return np.load(path)
    source = file["l"]
    offset, size = snapshot_range(source, index)
    print(f"Reading snapshot {index} ({size / MIB:.1f} MiB)", flush=True)
    liquid = np.frombuffer(transfer.fetch(offset, size), dtype=source.dtype)
    liquid = liquid.reshape(source.shape[1:]).astype(np.float32)
    cache.mkdir(parents=True, exist_ok=True)
    np.save(path, liquid)
    return liquid


def periodic_components(liquid):
    """Yield (y, x, z) index arrays of each component, unwrapped across edges."""
    ny, nx, _ = liquid.shape
    tiled = np.tile(liquid > 0, (2, 2, 1))
    labels, _ = ndimage.label(tiled)
    for label, box in enumerate(ndimage.find_objects(labels), 1):
        if box is None:
            continue
        ys, xs, _ = box
        # Each component occurs up to four times. A copy that touches the
        # tiled array's edge (start 0 or stop 2n) may be a cut fragment of a
        # component that wraps around the domain, so keep exactly the copy
        # that starts in [1, n] on both axes and ends before 2n. A component
        # that starts at 0 without wrapping is then kept as its copy at n.
        if not (1 <= ys.start <= ny and 1 <= xs.start <= nx):
            continue
        if ys.stop - ys.start >= ny or xs.stop - xs.start >= nx:
            continue
        if ys.stop == 2 * ny or xs.stop == 2 * nx:
            continue
        local = np.nonzero(labels[box] == label)
        yield (local[0] + ys.start, local[1] + xs.start, local[2] + box[2].start)


def uniform_layers(z_edges, top):
    count = math.ceil((top - z_edges[0]) / SPACING)
    return z_edges[0] + SPACING * np.arange(count + 1)


def extract(liquid, cells, z_edges, density, radius_um):
    yy, xx, zz = cells
    ny, nx = liquid.shape[:2]
    y0, x0, z0 = yy.min(), xx.min(), zz.min()
    y1, x1, z1 = yy.max() + 1, xx.max() + 1, zz.max() + 1
    block = np.zeros((y1 - y0, x1 - x0, z1 - z0), np.float64)
    block[yy - y0, xx - x0, zz - z0] = liquid[yy % ny, xx % nx, zz]
    extinction = block * density[z0:z1] * (1.5 / (1000.0 * radius_um * 1e-6))
    # Conservative vertical remap to uniform 25 m layers, starting at the
    # component's lowest interface.
    src = z_edges[z0:z1 + 1]
    dst = uniform_layers(src, src[-1])
    overlap = np.maximum(0, np.minimum(dst[1:, None], src[None, 1:])
                         - np.maximum(dst[:-1, None], src[None, :-1]))
    weights = overlap / np.diff(dst)[:, None]
    resampled = np.einsum("yxz,kz->yxk", extinction, weights)
    return resampled, float(src[0])


# Rounded tops: how far each column's top moves toward the dome profile, and
# how much taller than the shape's highest column the dome may rise.
DOME_BLEND = 0.75
DOME_GROWTH = 1.25
# Turret lobes: horizontal scale (voxels) and relative height variation.
LOBE_SCALE = 2.0
LOBE_AMPLITUDE = 0.3


def round_top(texels, rng):
    """Raise each cloud into a domed, turreted top.

    The early LES snapshots hold shallow clouds whose tops are flat and
    densest just below a sharp upper edge (adiabatic liquid). Each column is
    moved toward a dome over the cloud's own footprint: the top height grows
    with the column's distance from the footprint edge, as a circular cap
    sqrt(2 d - d^2) of the normalised distance, modulated by smooth lobes so
    that lobed footprints form several turrets. A column's liquid profile is
    resampled from its lowest liquid to its new top, keeping the dense, sharp
    upper edge. Bases are unchanged.
    """
    ny, nx, nz = texels.shape
    present = texels > 0
    foot = present.any(axis=2)
    if foot.sum() < 4:
        return texels
    distance = ndimage.gaussian_filter(ndimage.distance_transform_edt(np.pad(foot, 1))[1:-1, 1:-1], 0.8)
    distance = np.where(foot, distance, 0.0)
    normal = np.clip(distance / max(distance.max(), 1e-6), 0.0, 1.0)
    lobes = ndimage.gaussian_filter(rng.standard_normal((ny, nx)), LOBE_SCALE)
    lobes /= max(np.abs(lobes).max(), 1e-6)
    tops = np.where(present.any(axis=2), nz - np.argmax(present[:, :, ::-1], axis=2), 0)
    lows = np.argmax(present, axis=2)
    dome = tops.max() * DOME_GROWTH * np.sqrt(2.0 * normal - normal**2)
    dome *= 1.0 + LOBE_AMPLITUDE * lobes
    target = DOME_BLEND * dome + (1.0 - DOME_BLEND) * tops
    height = int(math.ceil(max(target.max(), tops.max())))
    out = np.zeros((ny, nx, height), texels.dtype)
    for y, x in zip(*np.nonzero(foot)):
        low, top = int(lows[y, x]), int(tops[y, x])
        new_top = max(low + 1.0, float(target[y, x]))
        cells = int(math.ceil(new_top - low))
        # Centre of each new layer, mapped back into the original column.
        centre = low + (np.arange(cells) + 0.5) * (top - low) / (new_top - low)
        out[y, x, low:low + cells] = np.interp(centre, np.arange(nz) + 0.5, texels[y, x, :],
                                               left=0.0, right=0.0)
    return out


def pack(shapes):
    """Pack padded boxes into z-bands of 256 x 256 shelves."""
    order = sorted(range(len(shapes)), key=lambda i: -shapes[i]["texels"].shape[2])
    placements = {}
    band_z = 0
    band_depth = 0
    shelf_y = shelf_h = cursor_x = 0
    for i in order:
        sy, sx, sz = shapes[i]["texels"].shape
        if band_depth == 0:
            band_depth = sz
        if cursor_x + sx > ATLAS_XY:
            shelf_y += shelf_h
            cursor_x = shelf_h = 0
        if shelf_y + sy > ATLAS_XY:
            band_z += band_depth
            band_depth = sz
            shelf_y = shelf_h = cursor_x = 0
        placements[i] = (cursor_x, shelf_y, band_z)
        cursor_x += sx
        shelf_h = max(shelf_h, sy)
    return placements, band_z + band_depth


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--indices", default="480,560,640,720",
                        help="Comma-separated ten-second snapshot indices")
    parser.add_argument("--cache", type=Path, default=Path("target/colibri-les/library-raw"))
    parser.add_argument("--output", type=Path, default=Path("assets/clouds/les_cumulus_library.bin"))
    parser.add_argument("--per-octave", type=int, default=48,
                        help="Maximum shapes kept per diameter octave (largest first)")
    parser.add_argument("--radius-um", type=float, default=10.0)
    parser.add_argument("--budget-mib", type=int, default=200)
    parser.add_argument("--max-bytes", type=int, default=8 * MIB)
    args = parser.parse_args()
    indices = [int(v) for v in args.indices.split(",")]

    transfer = HttpRanges(args.budget_mib * MIB)
    with h5py.File(transfer, "r") as file:
        x = file["xt"][:]
        if not np.allclose(np.diff(x), SPACING):
            raise ValueError("Expected 25 m horizontal spacing")
        z_edges = np.asarray(file["zm"][:], dtype=np.float64)
        z_edges = np.append(z_edges, 2 * z_edges[-1] - z_edges[-2])
        density = np.asarray(file["dn0"][:], dtype=np.float64)
        times = np.asarray(file["time"][:])
        snapshots = [(i, load_snapshot(i, args.cache, transfer, file)) for i in indices]

    candidates = []
    stats = []
    for index, liquid in snapshots:
        columns = (liquid > 0).any(axis=2)
        bases = []
        found = []
        for cells in periodic_components(liquid):
            area = len(set(zip(cells[0].tolist(), cells[1].tolist()))) * SPACING**2
            diameter = 2 * math.sqrt(area / math.pi)
            if diameter < OCTAVES[0][0]:
                continue
            found.append((cells, area, diameter))
            bases.append(z_edges[cells[2].min()])
        stats.append({"index": index, "seconds": float(times[index]),
                      "cloud_cover": float(columns.mean()), "components": len(found)})
        reference = float(np.percentile(bases, 10)) if bases else 0.0
        for cells, area, diameter in found:
            texels, base = extract(liquid, cells, z_edges, density, args.radius_um)
            candidates.append({"texels": texels, "area": area, "diameter": diameter,
                               "base": base - reference, "reference": reference,
                               "index": index})
        print(f"snapshot {index}: cover {columns.mean():.3f}, {len(found)} clouds, "
              f"reference base {reference:.0f} m", flush=True)

    rng = np.random.default_rng(7)
    shapes = []
    histogram = {}
    for low, high in OCTAVES:
        group = [c for c in candidates if low <= c["diameter"] < high]
        histogram[f"{low:.0f}-{high:.0f}"] = len(group)
        group.sort(key=lambda c: -c["diameter"])
        if len(group) > args.per_octave:
            group = [group[i] for i in sorted(rng.choice(len(group), args.per_octave, replace=False))]
        shapes.extend(group)
    reference = float(np.median([c["reference"] for c in candidates]))

    for shape in shapes:
        shape["texels"] = round_top(shape["texels"], rng)
        peak = float(shape["texels"].max())
        padded = np.pad(shape["texels"], 1)
        shape["peak"] = peak
        shape["quantized"] = np.clip(np.round(padded / peak * 255.0), 0, 255).astype(np.uint8)
        shape["depth"] = (shape["texels"].shape[2]) * SPACING
        column = shape["texels"].sum(axis=2) * SPACING
        shape["tau"] = float(column[column > 0].mean())
        shape["texels"] = shape["quantized"]
    placements, depth = pack(shapes)
    atlas = np.zeros((depth, ATLAS_XY, ATLAS_XY), np.uint8)
    records = []
    for i, shape in enumerate(shapes):
        ox, oy, oz = placements[i]
        sy, sx, sz = shape["texels"].shape
        atlas[oz:oz + sz, oy:oy + sy, ox:ox + sx] = np.transpose(shape["texels"], (2, 0, 1))
        records.append(struct.pack("<6I6f", ox, oy, oz, sx, sy, sz, shape["peak"],
                                   shape["diameter"], shape["depth"], max(shape["base"], 0.0),
                                   shape["area"], shape["tau"]))
    if atlas.nbytes > args.max_bytes:
        raise ValueError(f"Atlas {atlas.nbytes} bytes exceeds --max-bytes; lower --per-octave")

    args.output.parent.mkdir(parents=True, exist_ok=True)
    with args.output.open("wb") as stream:
        stream.write(struct.pack("<8s4I3f", MAGIC, len(shapes), ATLAS_XY, ATLAS_XY, depth,
                                 SPACING, SPACING, reference))
        for record in records:
            stream.write(record)
        stream.write(atlas.tobytes())
    kept = {f"{lo:.0f}-{hi:.0f}": sum(lo <= s["diameter"] < hi for s in shapes)
            for lo, hi in OCTAVES}
    metadata = {
        "title": "Colibri LES cumulus shape library",
        "source": ATTRIBUTION, "doi": DOI, "license": "CC BY 4.0", "license_url": LICENSE,
        "archive": URL,
        "changes": ("Six-connected liquid-water components of the listed snapshots, reassembled "
                    "across the periodic domain, converted to visible extinction "
                    "(3 Qext LWC / 4 rho_w r_e, Qext = 2, r_e = "
                    f"{args.radius_um:g} um, LWC = dn0 l), conservatively remapped to "
                    "uniform 25 m layers, raised into domed, turreted tops (each column moved "
                    f"{DOME_BLEND:g} of the way to a cap over the footprint's distance-to-edge, "
                    f"up to {DOME_GROWTH:g} x the highest column, lobes +-{LOBE_AMPLITUDE:g}; "
                    "liquid profiles resampled to the new column height) and quantized to 8 "
                    "bits per shape."),
        "snapshots": stats,
        "reference_base_m": reference,
        "components_per_octave_m": histogram,
        "shapes_per_octave_m": kept,
        "shape_count": len(shapes),
        "atlas_xyz": [ATLAS_XY, ATLAS_XY, depth],
        "file_bytes": args.output.stat().st_size,
        "tool": "tools/prepare_colibri_les_library.py",
        "command": " ".join(sys.argv[1:]),
    }
    args.output.with_suffix(".json").write_text(json.dumps(metadata, indent=2) + "\n")
    print(json.dumps({k: metadata[k] for k in ("components_per_octave_m", "shapes_per_octave_m",
                                               "atlas_xyz", "file_bytes", "reference_base_m")},
                     indent=2))


if __name__ == "__main__":
    main()
