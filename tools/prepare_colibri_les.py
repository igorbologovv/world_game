#!/usr/bin/env python3
"""Extract one UCLA-LES liquid-water field and write a Colibri extinction texture."""

import argparse
import io
import json
from pathlib import Path
import math
import re
import struct
import urllib.request

import h5py
import numpy as np
from scipy import ndimage

DOI = "10.57970/5d0k9-q2n86"
URL = ("https://opendata.physik.lmu.de/dE1Eu0csvrgMT7s/"
       "shallow_convection_25m_10s_3d.nc")
LICENSE = "https://creativecommons.org/licenses/by/4.0/"
ATTRIBUTION = ("Fabian Jakub and Philipp Gregor (2022), UCLA-LES shallow cumulus "
               "dataset with 3D cloud output data, LMU Munich, Faculty of Physics")
MIB = 1024**2
PADDING = 3


class HttpRanges(io.RawIOBase):
    """Seekable HDF5 input; fetch only requested byte ranges with a hard budget."""

    def __init__(self, budget):
        self.budget = budget
        self.transferred = 0
        self.position = 0
        self.length = None
        self.head = self.fetch(0, 65536)

    def fetch(self, start, size):
        if self.transferred + size > self.budget:
            raise OSError("HTTP transfer budget exceeded")
        end = start + size - 1
        request = urllib.request.Request(
            URL, headers={"Range": f"bytes={start}-{end}", "Accept-Encoding": "identity"}
        )
        with urllib.request.urlopen(request, timeout=45) as response:
            span = re.fullmatch(rf"bytes {start}-{end}/(\d+)", response.headers.get("Content-Range", ""))
            if response.status != 206 or not span:
                raise OSError("LMU did not return the requested partial content")
            length = int(span[1])
            if self.length is not None and self.length != length:
                raise OSError("The archive size changed between requests")
            self.length = length
            # LMU uses the full archive size as Content-Length even for a 206.
            # Read exactly the verified range and then close the connection.
            data = response.read(size)
        self.transferred += len(data)
        if len(data) != size:
            raise OSError(f"Short HTTP range at {start}: {len(data)} of {size} bytes")
        return data

    def seek(self, offset, whence=io.SEEK_SET):
        origin = {io.SEEK_SET: 0, io.SEEK_CUR: self.position, io.SEEK_END: self.length}[whence]
        self.position = origin + offset
        return self.position

    def tell(self):
        return self.position

    def read(self, size=-1):
        size = min(size, self.length - self.position) if size >= 0 else self.length - self.position
        start = self.position
        end = start + size
        if size <= 0:
            return b""
        data = self.head[start:end] if end <= len(self.head) else self.fetch(start, size)
        self.position = end
        return data

    def readinto(self, buffer):
        data = self.read(len(buffer))
        buffer[:len(data)] = data
        return len(data)


def snapshot_range(liquid, index):
    offset = liquid.id.get_offset()
    if offset is None or liquid.chunks or liquid.dtype.kind != "f":
        raise ValueError("Remote extraction expects the publisher's contiguous floating-point l")
    size = math.prod(liquid.shape[1:]) * liquid.dtype.itemsize
    return offset + index * size, size


def empty_bounds(box, shape):
    return tuple(slice(span.start - PADDING, span.stop + PADDING) for span in box) if all(
        span.start >= PADDING and span.stop <= n - PADDING for span, n in zip(box, shape)
    ) else None


def select_cloud(liquid, z):
    # Positive liquid is the membership criterion. Retain all values of the
    # selected six-connected component, including tenuous edge cells.
    labels, _ = ndimage.label(liquid > 0)
    counts = np.bincount(labels.ravel())
    candidates = []
    for label, box in enumerate(ndimage.find_objects(labels), 1):
        if counts[label] < 100:
            continue
        bounds = empty_bounds(box, liquid.shape)
        if bounds is None or z[box[2].stop - 1] - z[box[2].start] < 250:
            continue
        block = labels[bounds]
        if np.any((block != 0) & (block != label)):
            continue
        values = liquid[box][labels[box] == label]
        candidates.append((float(values.sum()), label, bounds, box, int(counts[label])))
    if not candidates:
        raise ValueError("No developed cloud with three empty cells of separation in this snapshot")
    _, label, bounds, box, count = max(candidates)
    print(f"Selected component {label} with {count} cells at {box}", flush=True)
    return bounds, box, count


def edges(centers):
    centers = np.asarray(centers, dtype=np.float64)
    if not np.all(np.diff(centers) > 0):
        raise ValueError("Expected strictly ascending cell centers")
    return np.concatenate((
        [1.5 * centers[0] - 0.5 * centers[1]],
        0.5 * (centers[:-1] + centers[1:]),
        [1.5 * centers[-1] - 0.5 * centers[-2]],
    ))


def write_volume(file, index, output, radius_um, z_spacing, transfer):
    x = file["xt"][:]
    y = file["yt"][:]
    z = file["zt"][:]
    source = file["l"]
    if transfer:
        offset, size = snapshot_range(source, index)
        liquid = np.frombuffer(transfer.fetch(offset, size), dtype=source.dtype).reshape(source.shape[1:])
    else:
        liquid = source[index]
    if liquid.shape != (len(y), len(x), len(z)):
        raise ValueError("Expected l dimensions (time, y, x, z)")
    if not np.isfinite(liquid).all() or liquid.min() < 0:
        raise ValueError("Expected finite nonnegative liquid-water mixing ratios")
    bounds, cloud, cells = select_cloud(liquid, z)
    ys, xs, zs = bounds
    x_edges, y_edges = edges(x), edges(y)
    momentum = np.asarray(file["zm"][:], dtype=np.float64)
    first = np.searchsorted(momentum, z[zs.start], side="right") - 1
    z_edges = momentum[first:first + zs.stop - zs.start + 1]
    if (first < 0 or len(z_edges) != zs.stop - zs.start + 1
            or not np.all((z_edges[:-1] < z[zs]) & (z[zs] < z_edges[1:]))):
        raise ValueError("The simulation's zm interfaces do not bracket the cropped scalar layers")
    if not np.allclose(np.diff(x), 25.0) or not np.allclose(np.diff(y), 25.0):
        raise ValueError("Expected 25 m horizontal spacing")

    # beta_ext = 3 Q_ext rho_air l / (4 rho_water r_eff), with Q_ext = 2.
    air_density = np.asarray(file["dn0"][zs], dtype=np.float64)
    if not np.all(np.isfinite(air_density) & (air_density > 0)):
        raise ValueError("Expected finite positive base-state air density")
    extinction = liquid[bounds] * air_density * (1.5 / (1000.0 * radius_um * 1e-6))

    # Remap finite-volume cell means by vertical overlap. This retains column
    # optical depth and uses uniform texel spacing for GPU trilinear filtering.
    depth = math.ceil((z_edges[-1] - z_edges[0]) / z_spacing)
    if not 2 <= depth <= 256:
        raise ValueError("Choose a vertical spacing that yields between 2 and 256 texture layers")
    uniform_edges = np.linspace(z_edges[0], z_edges[-1], depth + 1)
    overlap = np.maximum(0, np.minimum(uniform_edges[1:, None], z_edges[None, 1:])
                         - np.maximum(uniform_edges[:-1, None], z_edges[None, :-1]))
    weights = overlap / np.diff(uniform_edges)[:, None]
    resampled = np.einsum("yxz,kz->kyx", extinction, weights)
    np.testing.assert_allclose(
        np.sum(extinction * np.diff(z_edges), axis=2),
        np.sum(resampled * np.diff(uniform_edges)[:, None, None], axis=0),
        atol=1e-10, rtol=1e-10,
    )
    texture = np.ascontiguousarray(resampled, dtype="<f2")
    if not np.isfinite(texture).all():
        raise ValueError("Extinction exceeds the R16Float range")
    if any(np.any(face) for face in (
        texture[0, :, :], texture[-1, :, :],
        texture[:, 0, :], texture[:, -1, :],
        texture[:, :, 0], texture[:, :, -1],
    )):
        raise ValueError("The exported texture needs empty outer texels. Try a finer vertical spacing.")
    dims = texture.shape[::-1]
    size = (float(x_edges[xs.stop] - x_edges[xs.start]),
            float(y_edges[ys.stop] - y_edges[ys.start]), float(z_edges[-1] - z_edges[0]))
    lower = float(z_edges[0])
    peak = np.array(np.unravel_index(resampled.argmax(), resampled.shape)[::-1])
    peak_m = ((peak + 0.5) / dims * size).tolist()
    metadata = {
        "source": ATTRIBUTION, "doi": DOI, "license": LICENSE, "archive": URL,
        "snapshot_index": index, "snapshot_seconds": float(file["time"][index]),
        "source_ranges_yxz": [[s.start, s.stop] for s in bounds],
        "component_bounds_yxz": [[s.start, s.stop] for s in cloud],
        "component_cells": cells, "z_interfaces": "zm",
        "liquid_layer_center_min_max_m": [float(z[cloud[2].start]), float(z[cloud[2].stop - 1])],
        "grid_xyz": dims, "size_xyz_m": size, "lower_altitude_m": lower,
        "peak_local_xyz_m": peak_m, "peak_extinction_m_inv": float(resampled.max()),
        "peak_vertical_optical_depth": float((resampled.sum(axis=0) * (size[2] / depth)).max()),
        "effective_radius_um": radius_um, "air_density": "UCLA-LES base-state dn0",
        "texture_bytes": texture.nbytes, "http_bytes": transfer.transferred if transfer else None,
    }
    output.parent.mkdir(parents=True, exist_ok=True)
    with output.open("wb") as stream:
        stream.write(struct.pack("<8s3I7f", b"COLLES01", *dims, *size, lower, *peak_m))
        stream.write(texture.tobytes())
    output.with_suffix(".json").write_text(json.dumps(metadata, indent=2) + "\n")
    print(json.dumps(metadata, indent=2))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source", type=Path, help="Local copy of the publisher's NetCDF")
    parser.add_argument("--index", type=int, required=True, help="Zero-based ten-second output index")
    parser.add_argument("--budget-mib", type=int, default=64)
    parser.add_argument("--inspect", action="store_true", help="Print range sizes without reading cloud data")
    parser.add_argument("--output", type=Path, default=Path("target/colibri-les/cloud.les"))
    parser.add_argument("--radius-um", type=float, default=10.0)
    parser.add_argument("--z-spacing", type=float, default=25.0)
    args = parser.parse_args()
    if args.index < 0 or args.budget_mib < 1:
        parser.error("Expected a nonnegative index and positive budget")
    if not all(math.isfinite(v) and v > 0 for v in (args.radius_um, args.z_spacing)):
        parser.error("Expected positive finite droplet radius and vertical spacing")
    transfer = None if args.source else HttpRanges(args.budget_mib * MIB)
    with h5py.File(args.source if args.source else transfer, "r") as file:
        if args.index >= file["l"].shape[0]:
            parser.error("Snapshot index outside the dataset")
        if transfer:
            offset, size = snapshot_range(file["l"], args.index)
            print(f"Snapshot {args.index}: bytes {offset:,}–{offset + size - 1:,} "
                  f"({size / MIB:.2f} MiB) of {transfer.length:,}", flush=True)
            if args.inspect:
                print(f"Archive: {transfer.length:,} bytes, metadata transferred: {transfer.transferred:,} bytes")
                for name in ("xt", "yt", "zt", "zm", "dn0", "time"):
                    field = file[name]
                    print(name, field.shape, field.attrs.get("units", b"").decode(), field[:5])
                return
            if transfer.transferred + size > transfer.budget:
                parser.error("Planned ranges exceed --budget-mib. Run --inspect first.")
        elif args.inspect:
            parser.error("--inspect applies only to the remote archive")
        write_volume(file, args.index, args.output, args.radius_um, args.z_spacing, transfer)


if __name__ == "__main__":
    main()
