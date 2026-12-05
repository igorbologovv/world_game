#!/usr/bin/env python3
"""Path-trace a Colibri LES texture in Mitsuba using exported capture poses."""

import argparse
import csv
from pathlib import Path
import struct
import time

import mitsuba as mi
import numpy as np


def read_volume(path):
    header = struct.Struct("<8s3I7f")
    with path.open("rb") as stream:
        magic, nx, ny, nz, sx, sy, sz, *_ = header.unpack(stream.read(header.size))
        if magic != b"COLLES01":
            raise ValueError("Expected a COLLES01 texture")
        voxels = np.frombuffer(stream.read(), dtype="<f2").astype(np.float32)
    return voxels.reshape(nz, ny, nx), [sx, sy, sz]


def vector(row, prefix):
    return [float(row[f"{prefix}_{axis}"]) for axis in "xyz"]


def render(pose, volume, bounds, width, height, samples, output):
    transform = mi.ScalarTransform4f
    # Mitsuba looks up the same float values at the same normalized positions.
    density = {
        "type": "gridvolume", "grid": volume, "to_world": transform.scale(bounds),
        "filter_type": "trilinear", "wrap_mode": "clamp",
    }
    medium = {
        "type": "heterogeneous", "sigma_t": density, "albedo": 0.999,
        "phase": {"type": "hg", "g": 0.80},
    }
    eye = vector(pose, "eye")
    sensor = {
        "type": "perspective", "fov": float(pose["fov_y_deg"]), "fov_axis": "y",
        "to_world": transform.look_at(origin=eye, target=vector(pose, "target"), up=vector(pose, "up")),
        "near_clip": 0.1, "far_clip": 100_000.0,
        "film": {"type": "hdrfilm", "width": width, "height": height,
                 "rfilter": {"type": "box"}},
    }
    if all(0 < value < size for value, size in zip(eye, bounds)):
        sensor["medium"] = {"type": "ref", "id": "cloud_medium"}
    scene = mi.load_dict({
        "type": "scene",
        "integrator": {"type": "volpath", "max_depth": 96, "rr_depth": 12},
        "sensor": sensor,
        "cloud_medium": medium,
        "cloud_box": {
            "type": "cube",
            "to_world": transform.translate(np.array(bounds) / 2) @ transform.scale(np.array(bounds) / 2),
            "bsdf": {"type": "null"},
            "interior": {"type": "ref", "id": "cloud_medium"},
        },
        "sun": {
            "type": "directional", "direction": [-value for value in vector(pose, "sun")],
            "irradiance": {"type": "rgb", "value": [1.0, 1.0, 1.0]},
        },
        "sky": {"type": "constant", "radiance": {"type": "rgb", "value": [0.12, 0.19, 0.30]}},
    })
    start = time.monotonic()
    image = mi.Bitmap(mi.render(scene, spp=samples, seed=430))
    name = pose["pose"]
    image.write(str(output / f"{name}.exr"))
    image.convert(mi.Bitmap.PixelFormat.RGB, mi.Struct.Type.UInt8, srgb_gamma=True).write(
        str(output / f"{name}.png")
    )
    print(f"{name}: {width}x{height}, {samples} spp, {time.monotonic() - start:.2f} s", flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("volume", type=Path)
    parser.add_argument("poses", type=Path)
    parser.add_argument("--output", type=Path, default=Path("target/colibri-les/mitsuba"))
    parser.add_argument("--case", nargs="+", default=["02-side", "03-above", "07-backlit"])
    parser.add_argument("--size", type=int, nargs=2, default=(768, 432), metavar=("WIDTH", "HEIGHT"))
    parser.add_argument("--samples", type=int, default=256)
    args = parser.parse_args()
    mi.set_variant("llvm_ad_rgb")
    voxels, bounds = read_volume(args.volume)
    grid = mi.VolumeGrid(voxels)
    with args.poses.open(newline="") as stream:
        poses = {row["pose"]: row for row in csv.DictReader(stream)}
    if any(name not in poses for name in args.case):
        parser.error(f"Choose poses in {args.poses}: {', '.join(poses)}")
    args.output.mkdir(parents=True, exist_ok=True)
    for name in args.case:
        render(poses[name], grid, bounds, *args.size, args.samples, args.output)


if __name__ == "__main__":
    main()
