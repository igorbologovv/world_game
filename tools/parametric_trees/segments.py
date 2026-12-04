"""Segment serialization and reference evaluation of tapered surfaces."""

import json
import struct
from collections import defaultdict
from dataclasses import dataclass

import numpy as np

ROOT = 0xFFFFFFFF
HEADER = struct.Struct("<4sHHI")
SEGMENT = struct.Struct("<8f2I")
UV_RECORD = struct.Struct("<4fi")
TAU = 2 * np.pi


@dataclass
class Segment:
    start: np.ndarray
    end: np.ndarray
    radius_start: float
    radius_end: float
    parent_id: int
    material_id: int

    def record(self):
        return (*self.start, *self.end, self.radius_start, self.radius_end,
                self.parent_id, self.material_id)

    def json(self):
        return {
            "start": self.start.tolist(), "end": self.end.tolist(),
            "radius_start": float(self.radius_start), "radius_end": float(self.radius_end),
            "parent_id": self.parent_id, "material_id": self.material_id,
        }


def rounded(segments):
    return [Segment(np.asarray(s.start, dtype="<f4").astype(float),
                    np.asarray(s.end, dtype="<f4").astype(float),
                    float(np.float32(s.radius_start)), float(np.float32(s.radius_end)),
                    int(s.parent_id), int(s.material_id)) for s in segments]


def write_records(path, magic, layout, records):
    with path.open("wb") as stream:
        stream.write(HEADER.pack(magic, 1, layout.size, len(records)))
        for record in records:
            stream.write(layout.pack(*record))


def read_records(path, magic, layout):
    data = path.read_bytes()
    signature, version, stride, count = HEADER.unpack_from(data)
    if (signature, version, stride) != (magic, 1, layout.size) or len(data) != HEADER.size + count * stride:
        raise ValueError(f"invalid segment/UV data in {path}")
    return list(layout.iter_unpack(data[HEADER.size:]))


def load_result(directory):
    data = json.loads((directory / "tree.json").read_text())
    records = read_records(directory / "tree.bin", b"PTRE", SEGMENT)
    segments = [Segment(np.array(s[:3]), np.array(s[3:6]), *s[6:]) for s in records]
    if [segment.json() for segment in segments] != data["segments"]:
        raise ValueError("JSON and binary segment data differ")
    uv = read_records(directory / "tree.uv.bin", b"PTUV", UV_RECORD)
    if len(uv) != len(segments):
        raise ValueError("UV record count differs from segment count")
    return data, segments, uv


def simplify_path(centers, radii, tolerance):
    """Keep joints and bound the combined center/radius error at source rings."""
    kept = {0, len(centers) - 1}
    pending = [(0, len(centers) - 1)]
    while pending:
        start, end = pending.pop()
        if end - start <= 1:
            continue
        vector = centers[end] - centers[start]
        offsets = centers[start + 1:end] - centers[start]
        t = np.clip(offsets @ vector / max(vector @ vector, 1e-20), 0, 1)
        radial = radii[start] + t * (radii[end] - radii[start])
        error = np.linalg.norm(offsets - t[:, None] * vector, axis=1)
        error += np.abs(radii[start + 1:end] - radial)
        score = error / (tolerance + .10 * radii[start + 1:end])
        worst = np.argmax(score)
        if score[worst] > 1:
            split = start + 1 + worst
            kept.add(split)
            pending.extend(((start, split), (split, end)))
    return sorted(kept)


def unit(vector):
    return vector / np.linalg.norm(vector)


def transport(reference, previous, current):
    """Rotate a seam between two ring normals by the shortest arc."""
    axis = np.cross(previous, current)
    cosine = previous @ current
    if cosine > -1 + 1e-8:
        reference = reference + np.cross(axis, reference) + (
            np.cross(axis, np.cross(axis, reference)) / (1 + cosine)
        )
    return unit(reference - current * (reference @ current))


def ring_frames(segments):
    """Derive two shared ring frames per segment and return continuation IDs."""
    starts = np.array([s.start for s in segments])
    ends = np.array([s.end for s in segments])
    axes = ends - starts
    lengths = np.linalg.norm(axes, axis=1)
    radii = np.array([(s.radius_start, s.radius_end) for s in segments])
    if (not np.isfinite(axes).all() or not np.isfinite(radii).all()
            or np.any(lengths <= 0) or np.any(radii < 0)):
        raise ValueError("invalid length or radius after f32 serialization")
    axes /= lengths[:, None]
    next_ids = {}
    for i, segment in enumerate(segments):
        parent = segment.parent_id
        if parent == ROOT:
            continue
        if not 0 <= parent < i:
            raise ValueError("expected parent-before-child ordering")
        if (np.array_equal(segment.start, ends[parent])
                and segment.radius_start == segments[parent].radius_end
                and axes[i] @ axes[parent] > -.95):
            previous = next_ids.get(parent)
            if previous is None or axes[i] @ axes[parent] > axes[previous] @ axes[parent]:
                next_ids[parent] = i
    normals = np.stack((axes, axes), axis=1)
    for i, j in next_ids.items():
        normals[i, 1] = normals[j, 0] = unit(axes[i] + axes[j])
    frames = np.empty((len(segments), 2, 2, 3))
    for i, segment in enumerate(segments):
        start, end = normals[i]
        parent = segment.parent_id
        if parent != ROOT and next_ids.get(parent) == i:
            reference = frames[parent, 1, 0]
        elif parent != ROOT:
            reference = transport(frames[parent, 1, 0], normals[parent, 1], start)
        else:
            reference = unit(np.cross(start, np.eye(3)[np.argmin(np.abs(start))]))
        frames[i, 0, 0] = reference
        frames[i, 1, 0] = transport(reference, start, end)
        frames[i, :, 1] = np.cross(normals[i], frames[i, :, 0])
    return frames, next_ids, lengths


def fit_uv(segments, frames, next_ids, lengths, source_rings):
    """Fit integer angular repeats and continuous endpoint phases to source UVs."""
    records = [None] * len(segments)
    continuations = set(next_ids.values())
    for i, segment in enumerate(segments):
        if i in continuations:
            continue
        chain = [i]
        while chain[-1] in next_ids:
            chain.append(next_ids[chain[-1]])
        parent = segment.parent_id
        v0 = 0.0
        if parent != ROOT:
            p = segments[parent]
            t = np.clip((segment.start - p.start) @ (p.end - p.start) / lengths[parent] ** 2, 0, 1)
            p_v0, p_v1 = records[parent][2:4]
            v0 = p_v0 + t * (p_v1 - p_v0)
        v = v0 + np.r_[0, np.cumsum(lengths[chain])] / 3.0
        repeat = 1
        phases = np.zeros(len(chain) + 1)
        samples = [source_rings.get((chain[0], 0))] + [
            source_rings.get((j, 1)) for j in chain
        ]
        if all(sample is not None for sample in samples):
            centers = [segment.start] + [segments[j].end for j in chain]
            bases = [frames[chain[0], 0]] + [frames[j, 1] for j in chain]
            angular_uv = []
            for (positions, uv), center, basis in zip(samples, centers, bases):
                xy = (positions - center) @ basis.T
                angle = np.arctan2(xy[:, 1], xy[:, 0]) / TAU
                angular_uv.append((angle, uv))
            largest_repeat = int(np.ceil(max(np.ptp(uv[:, 0]) for _, uv in angular_uv)))
            if largest_repeat <= 64:
                candidates = np.arange(-largest_repeat, largest_repeat + 1)
                # Favour the lowest magnitude if very low-sided source tubes alias.
                candidates = sorted(candidates, key=lambda value: (abs(value), value < 0))
                coherence = np.array([
                    np.exp(1j * TAU * (uv[:, :1] - theta[:, None] * candidates)).mean(axis=0)
                    for theta, uv in angular_uv
                ])
                best = np.argmax(np.abs(coherence).mean(axis=0) - 1e-6 * np.abs(candidates))
                repeat = int(candidates[best])
                phases = np.unwrap(np.angle(coherence[:, best])) / TAU
                v = np.array([np.median(uv[:, 1]) for _, uv in angular_uv])
        for offset, j in enumerate(chain):
            records[j] = (float(phases[offset]), float(phases[offset + 1]),
                          float(v[offset]), float(v[offset + 1]), repeat)
    return records


def uv_stats(segments, frames, next_ids, uv, source_rings):
    angular, axial = [], []
    for (i, end), (points, source_uv) in source_rings.items():
        segment = segments[i]
        center = segment.end if end else segment.start
        x, y = ((points - center) @ frames[i, end].T).T
        local_u = uv[i][end] + np.arctan2(y, x) / TAU * uv[i][4]
        u_delta = local_u - source_uv[:, 0]
        angular.extend(np.abs(u_delta - np.round(u_delta)))
        axial.extend(np.abs(uv[i][2 + end] - source_uv[:, 1]))
    return {
        "authored_endpoint_samples": len(angular),
        "authored_u_wrapped_p95_repeats": float(np.percentile(angular, 95)) if angular else None,
        "authored_v_absolute_p95_repeats": float(np.percentile(axial, 95)) if axial else None,
        "continuations_with_uv_discontinuity": sum(
            (uv[i][1], uv[i][3], uv[i][4]) != (uv[j][0], uv[j][2], uv[j][4])
            for i, j in next_ids.items()
        ),
    }


def junctions(segments, next_ids, lengths):
    """Find side branches attached to an exposed parent end."""
    result = []
    incoming = set(next_ids.values())
    for i, segment in enumerate(segments):
        parent_id = segment.parent_id
        if parent_id == ROOT or next_ids.get(parent_id) == i:
            continue
        parent = segments[parent_id]
        if parent_id not in next_ids and np.array_equal(segment.start, parent.end):
            parent_radius = parent.radius_end
        elif parent_id not in incoming and np.array_equal(segment.start, parent.start):
            parent_radius = parent.radius_start
        else:
            continue
        radius = min(segment.radius_start, parent_radius, lengths[i] / 2)
        if radius > 0:
            result.append((i, segment.start, radius))
    return result


def tube_surfaces(segments, uv, sides):
    """Tessellate the analytical rings temporarily for previews and error sampling."""
    frames, next_ids, lengths = ring_frames(segments)
    incoming = set(next_ids.values())
    angles = np.linspace(0, TAU, sides + 1)
    directions = np.column_stack((np.cos(angles), np.sin(angles)))
    directions[-1] = directions[0]
    a = np.arange(sides)
    b = a + sides + 1
    sides_faces = np.concatenate((np.column_stack((a, a + 1, b)),
                                  np.column_stack((a + 1, b + 1, b))))
    for i, (segment, (u0, u1, v0, v1, repeat)) in enumerate(zip(segments, uv)):
        starts = segment.start + segment.radius_start * (directions @ frames[i, 0])
        ends = segment.end + segment.radius_end * (directions @ frames[i, 1])
        points = np.vstack((starts, ends, segment.start, segment.end))
        t = angles / TAU
        texcoords = np.column_stack((np.r_[u0 + t * repeat, u1 + t * repeat, u0, u1],
                                     np.r_[np.full(len(t), v0), np.full(len(t), v1), v0, v1]))
        faces = [sides_faces]
        if i not in incoming and segment.radius_start > 0:
            faces.append(np.column_stack((a + 1, a, np.full(sides, len(points) - 2))))
        if i not in next_ids and segment.radius_end > 0:
            faces.append(np.column_stack((b, b + 1, np.full(sides, len(points) - 1))))
        yield segment.material_id, points, np.concatenate(faces), texcoords

    for i, center, radius in junctions(segments, next_ids, lengths):
        u0, _, v0, _, repeat = uv[i]
        latitudes = np.linspace(-np.pi / 2, np.pi / 2, sides // 2 + 1)
        xy = np.cos(latitudes)[:, None, None] * directions
        xyz = np.concatenate((xy, np.broadcast_to(np.sin(latitudes)[:, None, None],
                                                  xy.shape[:2] + (1,))), axis=2)
        points = center + radius * xyz.reshape(-1, 3)
        coords = np.column_stack((np.tile(u0 + angles / TAU * repeat, len(latitudes)),
                                  np.repeat(v0 + latitudes * radius / 3, sides + 1)))
        faces = np.concatenate([sides_faces + j * (sides + 1) for j in range(len(latitudes) - 1)])
        yield segments[i].material_id, points, faces, coords
