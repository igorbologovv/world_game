#!/usr/bin/env python3
"""Convert a static, material-separated GLB tree to parametric wood."""

import argparse
import hashlib
import json
import os
import time
from pathlib import Path

import numpy as np
from scipy.spatial import cKDTree

import adtree
from segments import (
    ROOT, SEGMENT, UV_RECORD, Segment, fit_uv, junctions, read_records, ring_frames,
    rounded, simplify_path, tube_surfaces, uv_stats, write_records,
)
from source import load_glb, material_metadata, sweep_geometry


def json_file(path, data):
    path.write_text(json.dumps(data, indent=2, allow_nan=False) + "\n")


def extract_sweeps(sweeps, tolerance, height):
    segments, source_rings = [], {}
    detached = 0
    original_lengths = []
    for sweep in sorted(sweeps, key=lambda s: -s.radii[0]):
        centers = sweep.centers.copy()
        original_lengths.append(float(np.linalg.norm(np.diff(centers, axis=0), axis=1).sum()))
        kept = simplify_path(centers, sweep.radii, tolerance)
        parent = ROOT
        if segments:
            start = np.array([s.start for s in segments])
            end = np.array([s.end for s in segments])
            axis = end - start
            t = np.clip(np.einsum("ij,ij->i", centers[0] - start, axis)
                        / np.einsum("ij,ij->i", axis, axis), 0, 1)
            candidates = np.where(t[:, None] == 1, end, start + t[:, None] * axis)
            distance = np.linalg.norm(candidates - centers[0], axis=1)
            radii = np.array([(s.radius_start, s.radius_end) for s in segments])
            local = radii[:, 0] + t * (radii[:, 1] - radii[:, 0])
            # Prefer axes near the child collar. Small radii cannot attract distant children.
            allowed = np.maximum(height * .004, .60 * local + .50 * sweep.radii[0])
            eligible = np.flatnonzero(distance <= allowed)
            if len(eligible):
                parent = int(eligible[np.argmin(distance[eligible])])
                centers[0] = candidates[parent]
            else:
                detached += 1
        for i, j in zip(kept, kept[1:]):
            segment_id = len(segments)
            if np.linalg.norm(centers[j] - centers[i]) < 1e-8:
                continue
            segments.append(Segment(centers[i], centers[j], sweep.radii[i], sweep.radii[j],
                                    parent, sweep.material))
            if sweep.uv:
                for side, ring in enumerate((i, j)):
                    source_rings[segment_id, side] = (sweep.rings[ring], sweep.uv[ring])
            parent = segment_id
    return segments, source_rings, {
        "wood_sweeps": len(sweeps),
        "source_sweep_edges": sum(len(s.centers) - 1 for s in sweeps),
        "source_sweep_axis_length_m": float(sum(original_lengths)),
        "additional_unattached_sweeps": detached,
    }


def sample_triangles(triangles, count, seed, mask=None):
    if mask is not None:
        triangles = triangles[mask]
    area = np.linalg.norm(np.cross(triangles[:, 1] - triangles[:, 0],
                                   triangles[:, 2] - triangles[:, 0]), axis=1)
    if not np.isfinite(area).all() or area.sum() <= 0:
        raise ValueError("cannot sample empty or invalid surface")
    rng = np.random.default_rng(seed)
    ids = rng.choice(len(triangles), count, p=area / area.sum())
    weights = rng.random((count, 2))
    weights = np.where(weights.sum(axis=1, keepdims=True) > 1, 1 - weights, weights)
    return np.einsum("ijk,ij->ik", triangles[ids],
                     np.column_stack((1 - weights.sum(axis=1), weights)))


def counts(primitives):
    return {
        "vertices": sum(len(item.positions) for item in primitives),
        "triangles": sum(len(item.faces) for item in primitives),
        "accessor_bytes": sum(item.bytes for item in primitives),
    }


def summarize(distances):
    return {
        "mean_m": float(distances.mean()),
        "rms_m": float(np.sqrt(np.mean(distances ** 2))),
        "median_m": float(np.median(distances)),
        "p95_m": float(np.percentile(distances, 95)),
        "max_m": float(distances.max()),
        "within_2cm_fraction": float(np.mean(distances <= .02)),
        "within_5cm_fraction": float(np.mean(distances <= .05)),
        "within_10cm_fraction": float(np.mean(distances <= .10)),
    }


def evaluate(segments, uv, original, original_sample, thin_sample, seed, sides):
    parts = [points[faces] for _, points, faces, _ in tube_surfaces(segments, uv, sides)]
    generated = np.concatenate(parts)
    reconstruction = sample_triangles(generated, len(original_sample), seed + 3)
    forward = cKDTree(reconstruction)
    errors = forward.query(original_sample)[0]
    reverse = cKDTree(original_sample).query(reconstruction)[0]
    result = {
        "source_to_reconstruction": summarize(errors),
        "reconstruction_to_source": summarize(reverse),
        "chamfer_mean_m": float((errors.mean() + reverse.mean()) / 2),
        "chamfer_squared_mean_m2": float((np.mean(errors ** 2) + np.mean(reverse ** 2)) / 2),
        "source_bounds_m": [original.min(axis=(0, 1)).tolist(), original.max(axis=(0, 1)).tolist()],
        "reconstructed_bounds_m": [generated.min(axis=(0, 1)).tolist(),
                                   generated.max(axis=(0, 1)).tolist()],
    }
    if thin_sample is not None:
        result["thin_source_to_reconstruction"] = summarize(forward.query(thin_sample)[0])
    return result


def topology_stats(segments, lengths, continuation, source_stats):
    incoming = np.zeros(len(segments), dtype=int)
    max_attachment_error = 0.0
    for segment in segments:
        if segment.parent_id == ROOT:
            continue
        incoming[segment.parent_id] += 1
        parent = segments[segment.parent_id]
        axis = parent.end - parent.start
        t = np.clip((segment.start - parent.start) @ axis / (axis @ axis), 0, 1)
        max_attachment_error = max(
            max_attachment_error, float(np.linalg.norm(segment.start - parent.start - t * axis)),
        )
    return {
        **source_stats,
        "segment_count": len(segments),
        "root_segments": sum(s.parent_id == ROOT for s in segments),
        "continuations": len(continuation),
        "branch_attachments": sum(s.parent_id != ROOT for s in segments) - len(continuation),
        "terminal_segments": int(np.count_nonzero(incoming == 0)),
        "joint_balls": len(junctions(segments, continuation, lengths)),
        "maximum_centerline_attachment_error_m": max_attachment_error,
        "total_axis_length_m": float(lengths.sum()),
        "median_radius_m": float(np.median([[s.radius_start, s.radius_end] for s in segments])),
    }


def export(output, method, segments, ring_samples, source_stats, data, wood, foliage):
    segments = rounded(segments)
    frames, next_ids, lengths = ring_frames(segments)
    uv = fit_uv(segments, frames, next_ids, lengths, ring_samples)
    write_records(output / "tree.bin", b"PTRE", SEGMENT, [s.record() for s in segments])
    write_records(output / "tree.uv.bin", b"PTUV", UV_RECORD, uv)
    tree = {
        "version": 1,
        "source_glb": data["source_glb"],
        "source_sha256": data["source_sha256"],
        "coordinates": "glTF scene coordinates, Y up, metres",
        "method": method,
        "root_parent_id": ROOT,
        "wood_materials": data["wood_materials"],
        "foliage_primitives": [item.reference for item in foliage],
        "uv": {"file": "tree.uv.bin", "record": ["u_start", "u_end", "v_start", "v_end", "u_repeats"]},
    }
    # Keep one human-readable segment per line.
    with (output / "tree.json").open("w") as stream:
        stream.write(json.dumps(tree, indent=2)[:-2] + ',\n  "segments": [\n')
        stream.write(",\n".join(f"    {json.dumps(segment.json())}" for segment in segments))
        stream.write("\n  ]\n}\n")
    uv = read_records(output / "tree.uv.bin", b"PTUV", UV_RECORD)
    accessor_bytes = counts(wood)["accessor_bytes"]
    foliage_bytes = counts(foliage)["accessor_bytes"]
    binary_bytes = (output / "tree.bin").stat().st_size
    uv_bytes = (output / "tree.uv.bin").stat().st_size
    return segments, uv, {
        "method": method,
        "structure": topology_stats(segments, lengths, next_ids, source_stats),
        "uv": uv_stats(segments, frames, next_ids, uv, ring_samples),
        "size": {
            "segment_binary_bytes": binary_bytes,
            "uv_binary_bytes": uv_bytes,
            "json_bytes": (output / "tree.json").stat().st_size,
            "wood_to_segment_ratio": accessor_bytes / binary_bytes,
            "wood_to_segment_plus_uv_ratio": accessor_bytes / (binary_bytes + uv_bytes),
            "whole_tree_geometry_ratio_foliage_retained": (
                (accessor_bytes + foliage_bytes) / (binary_bytes + uv_bytes + foliage_bytes)
            ),
        },
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("glb", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--wood-material", action="append", default=[], metavar="NAME_OR_ID")
    parser.add_argument("--method", choices=("auto", "sweep", "adtree"), default="auto")
    parser.add_argument("--adtree", type=Path, help="AdTree executable for fallback or comparison")
    parser.add_argument("--compare-adtree", action="store_true")
    parser.add_argument("--adtree-output", type=Path, help="comparison output (default: OUTPUT/adtree)")
    parser.add_argument("--cloud-samples", type=int, default=150000)
    parser.add_argument("--error-samples", type=int, default=250000)
    parser.add_argument("--thin-samples", type=int, default=100000)
    parser.add_argument("--fit-tolerance", type=float, default=.008, metavar="METRES")
    parser.add_argument("--weld-tolerance", type=float, default=1e-5, metavar="METRES")
    parser.add_argument("--seed", type=int, default=42)
    args = parser.parse_args()
    if args.compare_adtree and args.method == "adtree":
        parser.error("--compare-adtree requires the sweep path")
    if args.adtree_output and not args.compare_adtree:
        parser.error("--adtree-output requires --compare-adtree")
    if min(args.cloud_samples, args.error_samples, args.thin_samples) <= 0:
        parser.error("sample counts must be positive")
    if not np.isfinite([args.fit_tolerance, args.weld_tolerance]).all() or min(
        args.fit_tolerance, args.weld_tolerance
    ) <= 0:
        parser.error("fit and weld tolerances must be finite and positive")
    if args.compare_adtree or args.method == "adtree":
        if not args.adtree:
            parser.error("--adtree is required for the requested method")

    started = time.perf_counter()
    document, wood, foliage = load_glb(args.glb, args.wood_material)
    positions = np.concatenate([p.positions for p in wood])
    triangles = np.concatenate([p.positions[p.faces] for p in wood])
    materials = np.repeat([p.material for p in wood], [len(p.faces) for p in wood])
    shape_groups = [sweep_geometry(p, args.weld_tolerance) for p in wood]
    sweeps = [s for group in shape_groups for s in group] if all(shape_groups) else []
    if not sweeps and (args.method == "sweep" or args.compare_adtree):
        parser.error("wood geometry did not pass annular-strip recognition")
    method = ("sweep" if sweeps else "adtree") if args.method == "auto" else args.method
    if method == "adtree" and not args.adtree:
        parser.error("wood geometry did not pass annular-strip recognition. Supply --adtree PATH")
    output = args.output.resolve()
    comparison = args.adtree_output.resolve() if args.adtree_output else output / "adtree"
    if args.compare_adtree and comparison == output:
        parser.error("comparison and sweep output directories must differ")
    output.mkdir(parents=True, exist_ok=True)
    data = {
        "source_glb": os.path.relpath(args.glb.resolve(), output),
        "source_sha256": hashlib.sha256(args.glb.read_bytes()).hexdigest(),
        "wood_materials": material_metadata(document, wood),
    }
    import_seconds = time.perf_counter() - started
    thin_mask = None
    if sweeps:
        radii = []
        for p, group in zip(wood, shape_groups):
            local = np.zeros(len(p.faces))
            for sweep in group:
                local[sweep.face_ids] = sweep.face_radii
            radii.append(local)
        thin_mask = np.concatenate(radii) <= .045
    options = {
        "cloud_samples": args.cloud_samples, "error_samples": args.error_samples,
        "thin_samples": args.thin_samples, "error_tube_sides": 24, "seed": args.seed,
        "fit_tolerance_m": args.fit_tolerance, "weld_tolerance_m": args.weld_tolerance,
        "thin_radius_threshold_m": .045,
        "source_thin_triangles": int(thin_mask.sum()) if thin_mask is not None else None,
    }
    original = {
        "whole_tree": counts(wood + foliage), "wood": counts(wood), "foliage": counts(foliage),
    }
    settings = options | {"glb_sha256": data["source_sha256"]}

    def convert(chosen, target):
        target.mkdir(parents=True, exist_ok=True)
        started = time.perf_counter()
        if chosen == "sweep":
            segments, samples, stats = extract_sweeps(sweeps, args.fit_tolerance, np.ptp(positions[:, 1]))
        else:
            cloud = sample_triangles(triangles, args.cloud_samples, args.seed)
            segments, stats = adtree.run(
                args.adtree.resolve(), cloud, positions, triangles, materials,
                args.fit_tolerance, target / "adtree.log",
            )
            samples = {}
        local_data = data | {"source_glb": os.path.relpath(args.glb.resolve(), target)}
        segments, uv, result = export(target, chosen, segments, samples, stats, local_data, wood, foliage)
        seconds = time.perf_counter() - started
        return target, segments, uv, result | {
            "source": original, "settings": settings,
            "timing_seconds": {
                "load_and_recognize": round(import_seconds, 4),
                "fit_uv_and_export": round(seconds, 4),
                "total_conversion": round(import_seconds + seconds, 4),
            },
        }

    outputs = [convert(method, output)]
    if args.compare_adtree:
        outputs.append(convert("adtree", comparison))
    original_sample = sample_triangles(triangles, args.error_samples, args.seed + 1)
    independent_source = sample_triangles(triangles, args.error_samples, args.seed + 4)
    source_tree = cKDTree(original_sample)
    sampling_baseline = float((
        source_tree.query(independent_source)[0].mean()
        + cKDTree(independent_source).query(original_sample)[0].mean()
    ) / 2)
    thin_sample = None
    if thin_mask is not None and np.any(thin_mask):
        thin_sample = sample_triangles(triangles, args.thin_samples, args.seed + 2, thin_mask)
    for target, segments, uv, result in outputs:
        started = time.perf_counter()
        result["error"] = evaluate(segments, uv, triangles, original_sample, thin_sample,
                                   args.seed, options["error_tube_sides"])
        result["error"]["source_self_chamfer_sample_baseline_m"] = sampling_baseline
        result["timing_seconds"]["error_measurement"] = round(time.perf_counter() - started, 4)
        json_file(target / "metrics.json", result)
        print(f'{result["method"]}: {len(segments)} segments, {result["structure"]["root_segments"]} roots, '
              f'{result["error"]["chamfer_mean_m"] * 100:.2f} cm Chamfer, {target}')


if __name__ == "__main__":
    main()
