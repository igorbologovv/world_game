#!/usr/bin/env python3
"""Convert an official Disney VDB level to an uncompressed Colibri texture."""

import argparse
import csv
import json
import math
import os
from pathlib import Path
import struct
import xml.etree.ElementTree as ET

import numpy as np

ROOT = Path("target/colibri-disney")
DATASET = ROOT / "downloads/wdas_cloud"
LODS = ("full", "half", "quarter", "eighth", "sixteenth")
LICENSE = "https://creativecommons.org/licenses/by-sa/3.0/"
SOURCE = "https://www.disneyanimation.com/resources/clouds/"
METERS_PER_UNIT = 8.0
BASE_METERS = 1100.0
PADDING = 1
REFERENCE_WIDTH = 333
REFERENCE_HEIGHT = 180
Y_UP_TO_Z_UP = np.array(((1, 0, 0), (0, 0, -1), (0, 1, 0)))


def vdb_path(root, lod):
    suffix = "" if lod == "full" else "_" + lod
    return root / f"wdas_cloud{suffix}.vdb"


def layout(vdb):
    transform = vdb.transform
    if not transform.isLinear:
        raise ValueError("The density grid must have a linear index-to-world transform")
    origin = np.array(transform.indexToWorld((0, 0, 0)))
    axes = np.array([transform.indexToWorld(unit) for unit in np.eye(3)]).T - origin[:, None]
    local_axes = Y_UP_TO_Z_UP @ axes
    # The official grids are axis-aligned. Check for permutation and sign
    # flips rather than silently resampling a rotated or sheared replacement.
    index_axes = np.argmax(abs(local_axes), axis=1)
    diagonal = local_axes[np.arange(3), index_axes]
    expected = np.zeros((3, 3))
    expected[np.arange(3), index_axes] = diagonal
    if (len(set(index_axes)) != 3 or np.any(abs(diagonal) < 1e-10)
            or not np.allclose(local_axes, expected, rtol=1e-7, atol=1e-10)):
        raise ValueError("Expected an axis-aligned VDB affine transform")
    metadata = vdb.metadata
    low = np.array(metadata["file_bbox_min"]) - PADDING
    high = np.array(metadata["file_bbox_max"]) + PADDING
    native_dims = high - low + 1
    dims = native_dims[index_axes]
    half_voxel = abs(diagonal) * 0.5
    first = Y_UP_TO_Z_UP @ origin + local_axes @ low
    last = Y_UP_TO_Z_UP @ origin + local_axes @ high
    return low, native_dims, dims, index_axes, diagonal, np.minimum(first, last) - half_voxel


def read_scene(root):
    scene = ET.parse(root / "wdas_cloud_mitsuba_scene.xml")
    sensor = scene.find("./sensor")
    eye = sensor.find("./transform/lookat")
    light = scene.find("./emitter[@type='directional']/vector")
    film = sensor.find("./film")
    width, height = (int(film.find(f"./integer[@name='{axis}']").get("value"))
                     for axis in ("width", "height"))
    fov = math.radians(float(sensor.find("./float[@name='fov']").get("value")))
    axis = sensor.find("./string[@name='fovAxis']").get("value")
    if axis != "x" or (width, height) != (REFERENCE_WIDTH, REFERENCE_HEIGHT):
        raise ValueError("Unexpected Disney reference camera film or FOV axis")
    return {
        "eye": [float(x) for x in eye.get("origin").split(",")],
        "target": [float(x) for x in eye.get("target").split(",")],
        "up": [float(x) for x in eye.get("up").split(",")],
        "sun": [-float(light.get(axis)) for axis in "xyz"],
        "fov_y_degrees": math.degrees(2 * math.atan(math.tan(fov / 2) * height / width)),
        "film_xy": [width, height],
        "density_scale": float(scene.find("./medium/float[@name='scale']").get("value")),
        "phase_g": float(scene.find("./medium/phase/float[@name='g']").get("value")),
    }


def save_pose(csv_path, scene, lower_corner, scale):
    def position(name):
        return (Y_UP_TO_Z_UP @ scene[name] - lower_corner) * scale

    def direction(name):
        vector = Y_UP_TO_Z_UP @ scene[name]
        return vector / np.linalg.norm(vector)

    fields = [f"{name}_{axis}" for name in ("eye", "target", "up", "sun") for axis in "xyz"]
    with csv_path.open("w", newline="") as stream:
        writer = csv.writer(stream)
        writer.writerow(["pose", *fields, "fov_y_deg"])
        writer.writerow(["10-mitsuba-match", *position("eye"), *position("target"),
                         *direction("up"), *direction("sun"), scene["fov_y_degrees"]])


def convert(openvdb, root, output, lod, limit_mib, max_axis, inspect):
    source = vdb_path(root, lod)
    meta = openvdb.readGridMetadata(str(source), "density")
    low, native_dims, dims, axes, diagonal, corner = layout(meta)
    bytes_required = int(math.prod(dims)) * 2
    print(f"{lod}: {' × '.join(map(str, dims))} texels, {bytes_required:,} bytes "
          f"R16Float ({bytes_required / 2**20:.1f} MiB)", flush=True)
    if inspect:
        return
    if max(dims) > max_axis or bytes_required > limit_mib * 2**20:
        raise ValueError(f"{lod} exceeds {limit_mib} MiB or the {max_axis}-texel axis limit. "
                         "Choose an official smaller LOD or set limits for a larger GPU.")
    scene = read_scene(root)
    grid = openvdb.read(str(source), "density")
    bounds = grid.evalActiveVoxelBoundingBox()
    if not (np.array_equal(bounds[0], low + PADDING)
            and np.array_equal(bounds[1], low + native_dims - 1 - PADDING)
            and grid.background == 0):
        raise ValueError("The actual active VDB bounds or background disagree with the file metadata")

    # Convert the uniform world scale while preserving optical depth. Match
    # the full grid's minimum active height at 1,100 m for all source levels.
    full = openvdb.readGridMetadata(str(vdb_path(root, "full")), "density")
    _, _, _, _, full_step, full_corner = layout(full)
    base = BASE_METERS + (corner[2] - full_corner[2] - abs(full_step[2]) * PADDING) * METERS_PER_UNIT
    size = dims * abs(diagonal) * METERS_PER_UNIT
    source_z = int(axes[2])
    if diagonal[2] <= 0:
        raise ValueError("Expected the vertical index axis to increase with altitude")
    negative_count = 0
    min_density = 0.0
    peak_value = -1.0
    peak = np.zeros(3)
    output.parent.mkdir(parents=True, exist_ok=True)
    temporary = output.with_suffix(output.suffix + ".partial")
    with temporary.open("wb") as stream:
        stream.write(struct.pack("<8s3I7f", b"COLDIS01", *dims, *size, base, *peak))
        for start in range(0, int(dims[2]), 8):
            shape = native_dims.copy()
            shape[source_z] = min(8, dims[2] - start)
            offset = low.copy()
            offset[source_z] += start
            slab = np.empty(tuple(shape), dtype=np.float32)
            grid.copyToArray(slab, tuple(map(int, offset)))
            zyx = slab.transpose(tuple(axes[::-1]))
            for axis, step in enumerate(diagonal):
                if step < 0:
                    zyx = np.flip(zyx, axis=2-axis)
            if not np.isfinite(zyx).all():
                raise ValueError("Expected finite density")
            # Houdini's shipped resamples can have a tiny negative filter
            # undershoot. The medium has zero extinction at those samples.
            min_density = min(min_density, float(zyx.min()))
            negative_count += int(np.count_nonzero(zyx < 0))
            np.maximum(zyx, 0.0, out=zyx)
            zyx *= scene["density_scale"] / METERS_PER_UNIT
            where = int(zyx.argmax())
            largest = float(zyx.flat[where])
            if largest > peak_value:
                peak_value = largest
                z, y, x = np.unravel_index(where, zyx.shape)
                peak = (np.array([x, y, z + start]) + 0.5) * size / dims
            texture = np.ascontiguousarray(zyx, dtype="<f2")
            if not np.isfinite(texture).all():
                raise ValueError("Extinction exceeds the R16Float range")
            stream.write(texture.tobytes())
        if peak_value <= 0:
            raise ValueError("The selected VDB grid contains no positive density")
        stream.seek(36)
        stream.write(struct.pack("<3f", *peak))
    temporary.replace(output)
    save_pose(output.with_suffix(".pose.csv"), scene, corner, METERS_PER_UNIT)
    metadata = {
        "attribution": "Walt Disney Animation Studios Cloud Data Set, © 2017 Disney Enterprises, Inc.",
        "photo_reference": "Kevin Udy, https://coclouds.com/436/cumulus/2012-07-26/",
        "license": LICENSE, "source": SOURCE, "source_vdb": source.name, "lod": lod,
        "active_bounds_ijk": bounds, "box_lower_corner_scene_xyz": corner.tolist(),
        "scene_meters_per_unit": METERS_PER_UNIT, "scene": scene,
        "grid_xyz": dims.tolist(), "size_xyz_m": size.tolist(), "lower_altitude_m": base,
        "texture_bytes": bytes_required, "peak_extinction_m_inv": peak_value,
        "negative_density_samples_clamped": negative_count, "source_density_min": min_density,
        "changes": "Padded active bounds, Y-up to Z-up, extinction units, binary16 rounding.",
    }
    output.with_suffix(".json").write_text(json.dumps(metadata, indent=2) + "\n")
    print(f"Wrote {output} ({', '.join(f'{v:.1f}' for v in size)} m)", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--dataset", type=Path, default=DATASET)
    parser.add_argument("--output-dir", type=Path, default=ROOT / "volumes")
    parser.add_argument("--lod", choices=(*LODS, "all"), default="quarter")
    parser.add_argument("--inspect", action="store_true", help="Plan from the VDB metadata only")
    parser.add_argument("--budget-mib", type=int, default=2048, help="Maximum texture payload")
    parser.add_argument("--max-axis", type=int, default=2048, help="Maximum 3D texture dimension")
    args = parser.parse_args()
    if args.budget_mib < 1 or args.max_axis < 2:
        parser.error("Budget and axis limit must be positive")
    if args.lod == "all" and not args.inspect:
        parser.error("Use --lod all --inspect to check each LOD before converting")
    # OpenVDB 13's Python binding can unload while TBB workers are still
    # exiting on Linux. Use one worker for this short-lived converter process.
    if hasattr(os, "sched_getaffinity"):
        os.sched_setaffinity(0, {min(os.sched_getaffinity(0))})
    import openvdb

    try:
        for lod in LODS if args.lod == "all" else (args.lod,):
            convert(openvdb, args.dataset, args.output_dir / f"{lod}.volume", lod,
                    args.budget_mib, args.max_axis, args.inspect)
    except (OSError, ValueError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
