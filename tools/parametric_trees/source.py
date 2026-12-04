"""Read static GLB triangle primitives and recognize open swept tubes."""

import json
import re
import struct
from collections import defaultdict
from dataclasses import dataclass
from urllib.parse import unquote

import numpy as np
from scipy.sparse import coo_matrix
from scipy.sparse.csgraph import connected_components
from scipy.spatial.transform import Rotation

COMPONENTS = {5120: "i1", 5121: "u1", 5122: "<i2", 5123: "<u2", 5125: "<u4", 5126: "<f4"}
WIDTHS = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4}
WOOD_WORDS = re.compile(r"bark|wood|trunk|branch", re.IGNORECASE)


@dataclass
class Primitive:
    reference: dict
    positions: np.ndarray
    faces: np.ndarray
    uv: np.ndarray | None
    bytes: int
    colors: np.ndarray | None = None

    @property
    def material(self):
        return self.reference["material_id"]


def load_glb(path, requested, *, allow_no_wood=False):
    content = path.read_bytes()
    magic, version, size, json_size, kind = struct.unpack_from("<4s4I", content)
    if (magic, version, size, kind) != (b"glTF", 2, len(content), 0x4E4F534A):
        raise ValueError(f"{path} is not a glTF 2.0 binary")
    document = json.loads(content[20:20 + json_size])
    bin_size, kind = struct.unpack_from("<2I", content, 20 + json_size)
    if kind != 0x004E4942 or len(document["buffers"]) != 1:
        raise ValueError("expected one embedded GLB geometry buffer")
    buffer = memoryview(content)[28 + json_size:28 + json_size + bin_size]
    materials = document.get("materials", [])
    if requested:
        unknown = set(requested) - {str(i) for i in range(len(materials))} - {
            item.get("name") for item in materials
        }
        if unknown:
            raise ValueError(f"unknown wood material(s): {', '.join(sorted(unknown))}")
        wood_ids = {
            i for i, item in enumerate(materials)
            if str(i) in requested or item.get("name") in requested
        }
    else:
        wood_ids = {
            i for i, item in enumerate(materials)
            if WOOD_WORDS.search(item.get("name", "")) and item.get("alphaMode", "OPAQUE") == "OPAQUE"
        }

    def accessor(index):
        item = document["accessors"][index]
        view = document["bufferViews"][item["bufferView"]]
        if "sparse" in item or view.get("buffer", 0) != 0 or "extensions" in view:
            raise ValueError("sparse and compressed geometry accessors are unsupported")
        dtype = np.dtype(COMPONENTS[item["componentType"]])
        width = WIDTHS[item["type"]]
        values = np.ndarray(
            (item["count"], width), dtype, buffer,
            view.get("byteOffset", 0) + item.get("byteOffset", 0),
            (view.get("byteStride", width * dtype.itemsize), dtype.itemsize),
        )
        if item.get("normalized"):
            values = np.maximum(values.astype(float) / np.iinfo(dtype).max, -1.0)
        return values, len(values) * width * dtype.itemsize

    def visit(node_index, parent):
        node = document["nodes"][node_index]
        local = np.eye(4)
        if "matrix" in node:
            local = np.array(node["matrix"]).reshape(4, 4).T
        else:
            local[:3, :3] = Rotation.from_quat(node.get("rotation", [0, 0, 0, 1])).as_matrix()
            local[:3, :3] *= node.get("scale", [1, 1, 1])
            local[:3, 3] = node.get("translation", [0, 0, 0])
        world = parent @ local
        if "mesh" in node:
            if "skin" in node or "EXT_mesh_gpu_instancing" in node.get("extensions", {}):
                raise ValueError("expected static, non-instanced tree geometry")
            for number, item in enumerate(document["meshes"][node["mesh"]]["primitives"]):
                if item.get("mode", 4) != 4 or "targets" in item or "extensions" in item:
                    raise ValueError("expected uncompressed, unmorphed triangle primitives")
                attrs = {name: accessor(index) for name, index in item["attributes"].items()}
                points = attrs["POSITION"][0] @ world[:3, :3].T + world[:3, 3]
                if "indices" in item:
                    indices, size = accessor(item["indices"])
                else:
                    indices, size = np.arange(len(points)), 0
                faces = indices.reshape(-1, 3)
                if np.linalg.det(world[:3, :3]) < 0:
                    faces = faces[:, [0, 2, 1]]
                material_id = item.get("material")
                material = materials[material_id] if material_id is not None else {}
                color = material.get("pbrMetallicRoughness", {}).get("baseColorTexture", {})
                texcoord = color.get("texCoord", 0)
                reference = {"node": node_index, "mesh": node["mesh"], "primitive": number,
                             "material_id": material_id}
                yield Primitive(
                    reference, points, faces, attrs.get(f"TEXCOORD_{texcoord}", (None, 0))[0],
                    size + sum(attribute[1] for attribute in attrs.values()),
                    attrs.get("COLOR_0", (None, 0))[0],
                )
        for child in node.get("children", []):
            yield from visit(child, world)

    scene = document.get("scene", 0)
    primitives = [
        item for node in document["scenes"][scene]["nodes"] for item in visit(node, np.eye(4))
    ]
    wood = [item for item in primitives if item.material in wood_ids]
    foliage = [item for item in primitives if item.material not in wood_ids]
    if not wood and not allow_no_wood:
        raise ValueError("no wood materials matched; specify --wood-material NAME or GLTF_MATERIAL_ID")
    return document, wood, foliage


def material_metadata(document, wood):
    def texture(info):
        if not info:
            return None
        index = info["index"]
        item = document["textures"][index]
        image_id = item.get("source", item.get("extensions", {}).get("KHR_texture_basisu", {}).get("source"))
        image = document["images"][image_id] if image_id is not None else {}
        uri = image.get("uri")
        return {
            "texture_id": index, "image_id": image_id, "texcoord": info.get("texCoord", 0),
            "image_uri": unquote(uri) if uri and not uri.startswith("data:") else None,
            "image_buffer_view": image.get("bufferView"), "sampler_id": item.get("sampler"),
        }

    result = []
    for index in sorted({p.material for p in wood}):
        item = document["materials"][index]
        pbr = item.get("pbrMetallicRoughness", {})
        result.append({
            "material_id": index,
            "name": item.get("name"),
            "textures": {
                "base_color": texture(pbr.get("baseColorTexture")),
                "normal": texture(item.get("normalTexture")),
                "metallic_roughness": texture(pbr.get("metallicRoughnessTexture")),
                "occlusion": texture(item.get("occlusionTexture")),
                "emissive": texture(item.get("emissiveTexture")),
            },
        })
    return result


@dataclass
class Sweep:
    centers: np.ndarray
    radii: np.ndarray
    rings: list
    uv: list | None
    face_ids: np.ndarray
    face_radii: np.ndarray
    material: int


def sweep_geometry(primitive, tolerance):
    """Recognize annular strips using welded topology. Return None on a mismatch."""
    points, inverse = np.unique(
        np.rint(primitive.positions / tolerance).astype(np.int64), axis=0, return_inverse=True,
    )
    count = len(points)
    raw_vertices = defaultdict(list)
    for vertex, welded in enumerate(inverse):
        raw_vertices[welded].append(vertex)
    positions = np.empty((count, 3))
    for welded, vertices in raw_vertices.items():
        positions[welded] = primitive.positions[vertices].mean(axis=0)
    faces = inverse[primitive.faces]
    edges, incidence = np.unique(
        np.sort(faces[:, [[0, 1], [1, 2], [2, 0]]].reshape(-1, 2), axis=1),
        return_counts=True, axis=0,
    )
    if np.any(edges[:, 0] == edges[:, 1]) or np.any(incidence > 2):
        return None
    graph = coo_matrix((np.ones(len(edges)), edges.T), shape=(count, count)).tocsr()
    graph = graph + graph.T
    n_components, labels = connected_components(graph, directed=False)
    vertex_groups, face_groups = defaultdict(list), defaultdict(list)
    neighbors = [set(graph.indices[graph.indptr[i]:graph.indptr[i + 1]]) for i in range(count)]
    boundaries = defaultdict(set)
    for a, b in edges[incidence == 1]:
        boundaries[a].add(b)
        boundaries[b].add(a)
    for index, label in enumerate(labels):
        vertex_groups[label].append(index)
    for index, face in enumerate(faces):
        face_groups[labels[face[0]]].append(index)

    sweeps = []
    for label in range(n_components):
        vertices = vertex_groups[label]
        open_vertices = set(vertices) & boundaries.keys()
        if not open_vertices or any(len(boundaries[v]) != 2 for v in open_vertices):
            return None
        first = {min(open_vertices)}
        pending = list(first)
        while pending:
            adjacent = boundaries[pending.pop()] - first
            first.update(adjacent)
            pending.extend(adjacent)
        other = open_vertices - first
        if len(first) < 3 or len(first) != len(other):
            return None

        rings = [sorted(first)]
        visited = set(first)
        while visited != set(vertices):
            ring = set().union(*(neighbors[v] for v in rings[-1])) - visited
            if len(ring) != len(first) or any(len(neighbors[v] & ring) != 2 for v in ring):
                return None
            rings.append(sorted(ring))
            visited.update(ring)
        if set(rings[-1]) != other:
            return None
        ring_points = positions[np.array(rings)]
        centers = ring_points.mean(axis=1)
        radii = np.linalg.norm(ring_points - centers[:, None], axis=2)
        mean_radii = radii.mean(axis=1)
        if np.any(mean_radii <= tolerance) or np.any(np.abs(radii - mean_radii[:, None]) > mean_radii[:, None] * .35):
            return None
        # Reject ladders and flat or skewed shells that happen to have strip connectivity.
        for center, ring, radius in zip(centers, ring_points, mean_radii):
            singular = np.linalg.svd(ring - center, compute_uv=False)
            if singular[1] < radius or singular[2] > .25 * singular[1]:
                return None

        ring_samples, ring_uv = [], []
        for ring in rings:
            ids = [vertex for welded in ring for vertex in raw_vertices[welded]]
            ring_samples.append(primitive.positions[ids])
            if primitive.uv is not None:
                ring_uv.append(primitive.uv[ids])
        uv_order = [np.median(uv[:, 1]) for uv in ring_uv]
        if mean_radii[0] < mean_radii[-1] or (
            np.isclose(mean_radii[0], mean_radii[-1]) and uv_order and uv_order[0] > uv_order[-1]
        ):
            rings.reverse()
            centers = centers[::-1]
            mean_radii = mean_radii[::-1]
            ring_samples.reverse()
            ring_uv.reverse()
        face_ids = np.array(face_groups[label])
        face_ring_radius = {v: r for ring, r in zip(rings, mean_radii) for v in ring}
        face_radii = np.array([
            np.mean([face_ring_radius[v] for v in face]) for face in faces[face_ids]
        ])
        sweeps.append(Sweep(centers, mean_radii, ring_samples, ring_uv or None,
                            face_ids, face_radii, primitive.material))
    return sweeps
