"""Adapter for the pinned AdTree CLI and its binary Easy3D skeleton PLY."""

import re
import subprocess
import tempfile
from pathlib import Path

import numpy as np
from scipy.spatial import cKDTree

from segments import ROOT, Segment, simplify_path


def run(executable, sample, vertices, triangles, material_ids, tolerance, log_path):
    with tempfile.TemporaryDirectory(prefix="parametric-adtree-") as directory:
        work = Path(directory)
        xyz = np.vstack((sample, np.unique(vertices, axis=0)))
        # glTF Y-up -> AdTree Z-up, with handedness preserved.
        np.savetxt(work / "wood.xyz", xyz[:, [0, 2, 1]] * [1, -1, 1], fmt="%.9g")
        result = subprocess.run(
            [executable, str(work / "wood.xyz"), str(work), "-s"],
            capture_output=True, text=True,
        )
        log_path.write_text(result.stdout.replace(str(work), "<temporary directory>") + result.stderr)
        ply = work / "wood_skeleton.ply"
        # This version reports 1 on successful single-file processing.
        if result.returncode not in (0, 1) or not ply.is_file():
            raise RuntimeError(f"AdTree failed with status {result.returncode}. See {log_path}")
        coords, pair_ids = read_ply(ply)
    segments, repairs = reconstruct(coords, pair_ids, triangles, material_ids, tolerance)
    dedup = re.search(r"removed too-close points\. num points: (\d+)", result.stdout)
    return segments, {
        "cloud_input_points": len(xyz),
        "cloud_points_after_adtree_dedup": int(dedup[1]) if dedup else None,
        "ply_vertices": len(coords),
        "ply_edges": len(pair_ids),
        **repairs,
    }


def read_ply(path):
    header, data = path.read_bytes().split(b"end_header\n", 1)
    if not header.startswith(b"ply\nformat binary_little_endian 1.0\n"):
        raise ValueError(f"{path}: expected AdTree's binary little-endian PLY")
    fields = re.search(
        rb"element vertex (\d+)\nproperty float x\nproperty float y\nproperty float z\n"
        rb"property float radius\nelement edge (\d+)\nproperty list uint32 int vertex_indices\n",
        header,
    )
    if fields is None:
        raise ValueError(f"{path}: unexpected PLY properties")
    n_vertices, n_edges = map(int, fields.groups())
    if len(data) != 16 * n_vertices + 12 * n_edges:
        raise ValueError(f"{path}: invalid PLY payload length")
    positions = np.frombuffer(data, dtype="<f4", count=n_vertices * 4).reshape(-1, 4)
    edges = np.frombuffer(data, dtype="<i4", offset=positions.nbytes).reshape(-1, 3)
    if (not len(edges) or np.any(edges[:, 0] != 2) or np.any(edges[:, 1:] < 0)
            or np.any(edges[:, 1:] >= len(positions)) or not np.isfinite(positions).all()):
        raise ValueError(f"{path}: invalid AdTree graph")
    return positions[:, [0, 2, 1, 3]].astype(float) * [1, 1, -1, 1], edges[:, 1:]


def spanning_forest(points, edges, edge_radii):
    """Keep short edges first when exact welding introduces cycles."""
    groups = list(range(len(points)))
    sizes = [1] * len(points)

    def find(vertex):
        while groups[vertex] != vertex:
            groups[vertex] = groups[groups[vertex]]
            vertex = groups[vertex]
        return vertex

    lengths = np.linalg.norm(points[edges[:, 1]] - points[edges[:, 0]], axis=1)
    order = np.lexsort((np.arange(len(edges)), -edge_radii.sum(axis=1), lengths))
    keep = np.zeros(len(edges), dtype=bool)
    for i in order:
        a, b = map(int, edges[i])
        a, b = find(a), find(b)
        if a == b:
            continue
        if sizes[a] < sizes[b]:
            a, b = b, a
        groups[b] = a
        sizes[a] += sizes[b]
        keep[i] = True
    labels = [find(i) for i in range(len(points))]
    return keep, labels


def reconstruct(positions, pairs, triangles, material_ids, tolerance):
    # AdTree serializes each smoothed path separately and repeats fork positions.
    points, inverse = np.unique(positions[:, :3], return_inverse=True, axis=0)
    edges = inverse[pairs]
    keep, labels = spanning_forest(points, edges, positions[pairs, 3])
    graph = [[] for _ in points]
    for (va, vb), (a, b) in zip(edges[keep], pairs[keep]):
        graph[va].append((int(vb), positions[a, 3], positions[b, 3]))
        graph[vb].append((int(va), positions[b, 3], positions[a, 3]))
    radii = np.zeros(len(points))
    np.maximum.at(radii, inverse, positions[:, 3])
    material_id = int(material_ids[0])
    tree = cKDTree(triangles.mean(axis=1)) if np.any(material_ids != material_id) else None

    components = {}
    for i, label in enumerate(labels):
        if graph[i]:
            components.setdefault(label, []).append(i)
    if not components:
        raise ValueError("AdTree export contains no nonzero-length edges")
    pending = []
    for ids in components.values():
        height = points[ids, 1]
        low = height <= height.min() + .05 * np.ptp(height)
        root = ids[int(np.argmax(np.where(low, radii[ids], -1)))]
        pending.extend((root, neighbor, a, b, ROOT) for neighbor, a, b in graph[root])

    segments = []
    while pending:
        start, child, a, b, parent = pending.pop()
        previous = start
        path, path_radii = [start], [a]
        while True:
            path.append(child)
            path_radii.append(b)
            if len(graph[child]) != 2:
                break
            following = next(edge for edge in graph[child] if edge[0] != previous)
            previous, child, _, b = child, *following
        axis = points[path]
        radial = np.maximum(0, path_radii)
        kept = simplify_path(axis, radial, tolerance)
        for i, j in zip(kept, kept[1:]):
            if tree is not None:
                material_id = int(material_ids[tree.query((axis[i] + axis[j]) / 2)[1]])
            segments.append(Segment(axis[i], axis[j], radial[i], radial[j], parent, material_id))
            parent = len(segments) - 1
        pending.extend(
            (child, following, a, b, parent)
            for following, a, b in graph[child] if following != previous
        )
    return segments, {
        "welded_graph_components": len(components),
        "welded_graph_discarded_edges": int(len(edges) - keep.sum()),
        "welded_graph_isolated_vertices": sum(not neighbors for neighbors in graph),
    }
