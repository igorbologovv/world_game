#!/usr/bin/env python3
"""Download the demo plants and adapt their source files to Colibri's GLB loader."""

import hashlib
import io
import json
import struct
import subprocess
from pathlib import Path

from PIL import Image


ROOT = Path(__file__).resolve().parents[1] / ".igor-cache/colibri-tropical-hd"
SOURCE = ROOT / "source"
MODELS = ROOT / "models"
INNERSCENE = "https://www.innerscene.com/api/library"
GLBS = {
    "coconut": (
        "https://cdn.mint.gg/owned-artifacts/"
        "8e3682817ae6257ad8068014018cf68763474c16a1012e605f82f0763c232825",
        "0d7ec0e181c5c94b5de2893368f6c65402f02a2c7dc919ca8ea80a3ad265006c",
        "mint-coconut",
    ),
    "banyan": (
        f"{INNERSCENE}/strangler-fig-banyan-style-tree-with-prop-roots-18-m-0b10f680/download",
        "e57f7bf58e94656e17e273ccbdc119e339f9bacd63c43e857e865ddbef9c6175",
        "innerscene-banyan",
    ),
    "banana": (
        f"{INNERSCENE}/banana-plant-with-a-bunch-of-bananas-905b58eb/download",
        "2422523041747172ddca54dde8c3c44f6ad79bb35030fc5505e2de0da54f0812",
        "innerscene-banana",
    ),
}


def fetch(url):
    return subprocess.check_output(["curl", "-fsSL", "--retry", "2", "--max-time", "90", url])


def atomic_write(path, data):
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_suffix(path.suffix + ".tmp")
    temporary.write_bytes(data)
    temporary.replace(path)


def download(path, url, algorithm, checksum):
    data = path.read_bytes() if path.exists() else None
    if data is not None and hashlib.new(algorithm, data).hexdigest() == checksum:
        return data
    data = fetch(url)
    if hashlib.new(algorithm, data).hexdigest() != checksum:
        raise ValueError(f"Checksum mismatch for {url}")
    atomic_write(path, data)
    return data


def write_glb(name, document, binary):
    encoded = json.dumps(document, separators=(",", ":")).encode()
    encoded += b" " * (-len(encoded) % 4)
    binary += b"\0" * (-len(binary) % 4)
    header = struct.pack("<4sII", b"glTF", 2, 28 + len(encoded) + len(binary))
    payload = header + struct.pack("<I4s", len(encoded), b"JSON") + encoded
    payload += struct.pack("<I4s", len(binary), b"BIN\0") + binary
    atomic_write(MODELS / f"{name}.glb", payload)
    print(f"{name}.glb  {hashlib.sha256(payload).hexdigest()}", flush=True)


def scale_scene(document, factor):
    scene = document["scenes"][document.get("scene", 0)]
    root = {"name": "Uniform demo scale", "children": scene["nodes"], "scale": [factor] * 3}
    scene["nodes"] = [len(document["nodes"])]
    document["nodes"].append(root)


def prepare_glb(name, url, checksum, source_name):
    data = download(SOURCE / f"{source_name}.glb", url, "sha256", checksum)
    end = 20 + struct.unpack_from("<I", data, 12)[0]
    document = json.loads(data[20:end])
    if name == "banana":
        soil = next(i for i, node in enumerate(document["nodes"]) if node.get("name") == "Soil mound")
        for node in document["nodes"]:
            if soil in node.get("children", []):
                node["children"].remove(soil)
    if name == "coconut":
        # This source is exported at display scale. Match the stock palm's 12 m height.
        position = document["meshes"][0]["primitives"][0]["attributes"]["POSITION"]
        bounds = document["accessors"][position]
        scale_scene(document, 12.0 / (bounds["max"][1] - bounds["min"][1]))
    write_glb(name, document, data[end + 8 :])


def bake_branch_uvs(document, binary):
    primitive = document["meshes"][0]["primitives"][2]
    material = document["materials"][primitive["material"]]
    pbr = material["pbrMetallicRoughness"]
    maps = (pbr["baseColorTexture"], pbr["metallicRoughnessTexture"], material["normalTexture"])
    transforms = [texture.pop("extensions")["KHR_texture_transform"] for texture in maps]
    if any(transform != transforms[0] for transform in transforms):
        raise ValueError("Expected the same branch UV transform for all three maps")
    sx, sy = transforms[0]["scale"]
    dx, dy = transforms[0]["offset"]
    accessor = document["accessors"][primitive["attributes"]["TEXCOORD_0"]]
    view = document["bufferViews"][accessor["bufferView"]]
    start = view["byteOffset"] + accessor.get("byteOffset", 0)
    stride = view.get("byteStride", 8)
    for offset in range(start, start + accessor["count"] * stride, stride):
        u, v = struct.unpack_from("<ff", binary, offset)
        struct.pack_into("<ff", binary, offset, u * sx + dx, v * sy + dy)
    document["extensionsUsed"].remove("KHR_texture_transform")
    document.get("extensionsRequired", []).remove("KHR_texture_transform")


def prepare_poly_haven(name, asset):
    directory = SOURCE / asset
    manifest_path = directory / "files.json"
    if not manifest_path.exists():
        atomic_write(manifest_path, fetch(f"https://api.polyhaven.com/files/{asset}"))
    manifest = json.loads(manifest_path.read_bytes())
    entry = manifest["gltf"]["2k"]["gltf"]

    def get(relative_path, spec):
        return download(directory / relative_path, spec["url"], "md5", spec["md5"])

    document = json.loads(get(f"{asset}_2k.gltf", entry))
    uri = document["buffers"][0].pop("uri")
    binary = bytearray(get(uri, entry["include"][uri]))
    leaf_color = f"textures/{asset}_leaves_diff_2k.jpg"
    alpha_spec = manifest["leaves_alpha"]["2k"]["png"]
    alpha = get(f"textures/{asset}_leaves_alpha_2k.png", alpha_spec)
    for image in document["images"]:
        uri = image.pop("uri")
        data = get(uri, entry["include"][uri])
        mime_type = "image/jpeg"
        if uri == leaf_color:
            color = Image.open(io.BytesIO(data)).convert("RGBA")
            mask = Image.open(io.BytesIO(alpha)).convert("I")
            color.putalpha(mask.point(lambda value: value / 257).convert("L"))
            output = io.BytesIO()
            color.save(output, format="PNG")
            data = output.getvalue()
            mime_type = "image/png"
        binary.extend(b"\0" * (-len(binary) % 4))
        image.update(mimeType=mime_type, bufferView=len(document["bufferViews"]))
        document["bufferViews"].append(
            {"buffer": 0, "byteOffset": len(binary), "byteLength": len(data)}
        )
        binary.extend(data)

    leaves = next(
        material for material in document["materials"] if material["name"].endswith("_leaves")
    )
    leaves.update(alphaMode="MASK", alphaCutoff=0.5)
    if asset == "island_tree_02":
        bake_branch_uvs(document, binary)
        scale_scene(document, 2.8)
    else:
        # Use the tallest of the four supplied trees, with no neighboring variants.
        document["scenes"][0]["nodes"] = [
            i for i, node in enumerate(document["nodes"]) if node["name"].endswith("_d")
        ]
        scale_scene(document, 2.6)
    document["buffers"][0]["byteLength"] = len(binary)
    write_glb(name, document, bytes(binary))


if __name__ == "__main__":
    for model, source in GLBS.items():
        prepare_glb(model, *source)
    prepare_poly_haven("island-tree", "island_tree_02")
    prepare_poly_haven("pachira", "pachira_aquatica_01")
