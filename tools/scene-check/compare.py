"""Compares what a program read from an exported file with the original.

    python compare.py original.glb read.json [--extra=name,...] [--hidden=name,...]
    python compare.py original.json read.json

The original is the design as a `.glb` (written by SolidCraft's own glTF exporter, which shares no
code with the FBX one) or another dump. The read file is a dump of blender_dump.py or UnityDump.cs.
Lengths are in millimetres with Z up. `--extra` names objects only the read file has, which a `.glb`
has no place for (folders, sketches, pictures); `--hidden` the ones the design hides, which a `.glb` can't
say either. Exits with 1 when anything differs.
"""

import json
import math
import re
import struct
import sys

import numpy as np

PLACE = 1e-3  # mm, over the size of the model (at least 1 mm) times 1e-6
ANGLE = 0.05  # degrees between directions
SHARE = 2e-3  # of a colour, metallic or roughness: files hold them in 8 bits here and there


def turn(q):
    x, y, z, w = q
    n = math.sqrt(x * x + y * y + z * z + w * w) or 1.0
    x, y, z, w = x / n, y / n, z / n, w / n
    return np.array(
        [
            [1 - 2 * (y * y + z * z), 2 * (x * y - w * z), 2 * (x * z + w * y)],
            [2 * (x * y + w * z), 1 - 2 * (x * x + z * z), 2 * (y * z - w * x)],
            [2 * (x * z - w * y), 2 * (y * z + w * x), 1 - 2 * (x * x + y * y)],
        ]
    )


class Object:
    def __init__(self, name, parent, place, rotation, scale, shown=True):
        self.name, self.parent, self.place, self.rotation, self.scale = name, parent, np.array(place), rotation, np.array(scale)
        self.shown = shown
        self.corners = np.zeros((0, 3, 3))  # triangles, corners, xyz in the world
        self.normals = np.zeros((0, 3, 3))
        self.uvs = None
        self.slots = []
        self.keys = None  # (name, weight, moved places with their moves), when the file read says


def read_glb(path):
    data = open(path, "rb").read()
    length = struct.unpack_from("<I", data, 12)[0]
    gltf, binary = json.loads(data[20 : 20 + length]), data[20 + length + 8 :]
    kinds = {5120: "<i1", 5121: "<u1", 5122: "<i2", 5123: "<u2", 5125: "<u4", 5126: "<f4"}
    wide = {"SCALAR": 1, "VEC2": 2, "VEC3": 3, "VEC4": 4}

    def read(at):
        a = gltf["accessors"][at]
        view = gltf["bufferViews"][a["bufferView"]]
        kind, n = np.dtype(kinds[a["componentType"]]), wide[a["type"]]
        start, step = view.get("byteOffset", 0) + a.get("byteOffset", 0), view.get("byteStride", kind.itemsize * n)
        rows = np.ndarray((a["count"], n), kind, binary, start, (step, kind.itemsize))
        return rows.astype(float) if kind.kind == "f" else rows.astype(int)

    # glTF has Y up and metres.
    up = np.array([[1000, 0, 0, 0], [0, 0, -1000, 0], [0, 1000, 0, 0], [0, 0, 0, 1]], float)
    objects = []

    def walk(at, parent, above):
        node = gltf["nodes"][at]
        local = np.array(node["matrix"], float).reshape(4, 4).T if "matrix" in node else np.eye(4)
        if "matrix" not in node:
            local[:3, :3] = turn(node.get("rotation", [0, 0, 0, 1])) * np.array(node.get("scale", [1, 1, 1]), float)
            local[:3, 3] = node.get("translation", [0, 0, 0])
        world = above @ local
        linear = (np.linalg.inv(above) if parent is not None else np.eye(4)) @ world
        scale = np.linalg.norm(linear[:3, :3], axis=0)
        found = Object(node.get("name", ""), parent, linear[:3, 3], linear[:3, :3] / scale, scale)
        objects.append(found)
        me = len(objects) - 1
        corners, normals, uvs = [], [], []
        for primitive in gltf["meshes"][node["mesh"]]["primitives"] if "mesh" in node else []:
            points = read(primitive["attributes"]["POSITION"])
            index = read(primitive["indices"]).ravel() if "indices" in primitive else np.arange(len(points))
            points = points @ world[:3, :3].T + world[:3, 3]
            corners.append(points[index].reshape(-1, 3, 3))
            if "NORMAL" in primitive["attributes"]:
                turned = read(primitive["attributes"]["NORMAL"]) @ np.linalg.inv(world[:3, :3])
                turned /= np.maximum(np.linalg.norm(turned, axis=1, keepdims=True), 1e-30)
                normals.append(turned[index].reshape(-1, 3, 3))
            if "TEXCOORD_0" in primitive["attributes"]:
                uv = read(primitive["attributes"]["TEXCOORD_0"]) * [1, -1] + [0, 1]
                uvs.append(uv[index].reshape(-1, 3, 2))
            material = primitive.get("material")
            found.slots += [gltf["materials"][material].get("name") if material is not None else None] * (len(index) // 3)
        if corners:
            found.corners = np.concatenate(corners)
            found.normals = np.concatenate(normals) if normals else None
            found.uvs = np.concatenate(uvs) if len(uvs) == len(corners) else None
        for child in node.get("children", []):
            walk(child, me, world)

    for root in gltf["scenes"][gltf.get("scene", 0)]["nodes"]:
        walk(root, None, up)
    # A design's objects are below one that turns and scales them for glTF.
    objects = [o for o in objects[1:]] if len(gltf["scenes"][0]["nodes"]) == 1 and not len(objects[0].corners) else objects
    if len(objects) < len(gltf["nodes"]):
        for o in objects:
            o.parent = None if o.parent == 0 else o.parent - 1
    materials = {}
    for m in gltf.get("materials", []):
        pbr = m.get("pbrMetallicRoughness", {})
        color = pbr.get("baseColorFactor", [1, 1, 1, 1])
        bent = m.get("extensions", {}).get("KHR_materials_transmission", {}).get("transmissionFactor", 0.0)
        materials[m.get("name")] = {
            "color": color[:3],
            "opacity": color[3] if m.get("alphaMode", "OPAQUE") != "OPAQUE" else 1.0,
            "metallic": pbr.get("metallicFactor", 1.0),
            "roughness": pbr.get("roughnessFactor", 1.0),
            "transmission": bent,
        }
    return "glTF", objects, materials


def read_dump(path):
    dump = json.load(open(path, encoding="utf-8"))
    # Unity's axes: X to the left as seen from the front, Y up, Z to the back, in metres.
    unity = dump.get("frame") == "unity"
    flip = np.array([[-1, 0, 0], [0, 0, -1], [0, 1, 0]], float) if unity else np.eye(3)
    size = 1000.0 if unity else 1.0
    objects = []
    at = {}
    for o in dump["objects"]:
        at[o.get("id", o["name"])] = len(objects)
        if unity:
            x, y, z, w = o["rotation"]
            rotation = turn([x, z, -y, w])
            scale = [o["scale"][0], o["scale"][2], o["scale"][1]]
        else:
            w, x, y, z = o["rotation"]
            rotation, scale = turn([x, y, z, w]), o["scale"]
        found = Object(o["name"], o["parent"], flip @ np.array(o["position"], float) * size, rotation, scale, o["shown"])
        if o["triangles"]:
            rows = [c for t in o["triangles"] for c in t[0]]
            found.corners = (np.array([r[0] for r in rows], float) @ flip.T * size).reshape(-1, 3, 3)
            found.normals = (np.array([r[1] for r in rows], float) @ flip.T).reshape(-1, 3, 3)
            if all(r[2] is not None for r in rows):
                found.uvs = np.array([r[2] for r in rows], float).reshape(-1, 3, 2)
            found.slots = [t[1] for t in o["triangles"]]
        found.keys = [
            (k["name"], k["weight"], np.array(k["moved"], float).reshape(-1, 2, 3) @ flip.T * size)
            for k in o.get("shape_keys", [])
            if isinstance(k, dict)
        ]
        objects.append(found)
    for o in objects:
        o.parent = at.get(o.parent)
    materials = {m["name"]: m for m in dump["materials"] if "color" in m}
    return dump["program"], objects, materials


def read(path):
    return read_glb(path) if path.lower().endswith(".glb") else read_dump(path)


def below_file_name(original, objects):
    """Without the one empty object Unity puts everything below, named after the file."""
    tops = [i for i, o in enumerate(objects) if o.parent is None]
    if len(tops) != 1 or len(objects[tops[0]].corners) or len(objects) != len(original) + 1:
        return objects
    top = tops[0]
    kept = [o for i, o in enumerate(objects) if i != top]
    for o in kept:
        o.parent = None if o.parent == top else o.parent - (o.parent > top)
    return kept


def without(objects, names):
    """Without the objects called `names`; what is below them goes to the one above."""

    def above(at):
        while at is not None and objects[at].name in names:
            at = objects[at].parent
        return at

    kept = [i for i, o in enumerate(objects) if o.name not in names]
    place = {old: new for new, old in enumerate(kept)}
    for i in kept:
        parent = above(objects[i].parent)
        objects[i].parent = None if parent is None else place[parent]
    return [objects[i] for i in kept]


def as_named(original, objects):
    """Blender gives each object a name of its own, so a second Bolt is Bolt.001 in it: named as the
    original has them. Returns how many it renamed."""
    known, count = {o.name for o in original}, 0
    for o in objects:
        plain = re.sub(r"\.\d{3,}$", "", o.name)
        # Blender takes 63 bytes, the number's among them.
        name = next((k for k in known if k == plain or (len(o.name.encode()) > 59 and k.startswith(plain))), None)
        if o.name not in known and name:
            o.name, count = name, count + 1
    return count


def path(objects, at):
    names, seen = [], 0
    while at is not None and seen < 1000:
        names.append(objects[at].name)
        at, seen = objects[at].parent, seen + 1
    return "/".join(reversed(names))


def closest(a, b):
    """For each row of `a` the nearest of `b`: its place and how far it is."""
    index, far = np.empty(len(a), int), np.empty(len(a))
    order = np.argsort(b[:, 0])
    line = b[order, 0]
    for i, p in enumerate(a):
        reach = 1.0
        while True:
            lo, hi = np.searchsorted(line, [p[0] - reach, p[0] + reach])
            if hi > lo:
                d = np.linalg.norm(b[order[lo:hi], :] - p, axis=1)
                k = int(np.argmin(d))
                if d[k] <= reach or (lo == 0 and hi == len(line)):
                    index[i], far[i] = order[lo + k], d[k]
                    break
            reach *= 8
    return index, far


class Report:
    def __init__(self):
        self.lines, self.bad = [], 0

    def say(self, what, wrong, detail):
        self.bad += bool(wrong)
        self.lines.append(f"{'NG' if wrong else 'ok'}  {what}: {detail}" + "".join(f"\n      {w}" for w in wrong[:12]))


def area(corners):
    return float(np.linalg.norm(np.cross(corners[:, 1] - corners[:, 0], corners[:, 2] - corners[:, 0]), axis=1).sum() / 2)


def volume(corners):
    return float(np.einsum("ij,ij->i", corners[:, 0], np.cross(corners[:, 1], corners[:, 2])).sum() / 6)


def main():
    args = [a for a in sys.argv[1:] if not a.startswith("--")]
    named = lambda option: next((a.split("=", 1)[1].split(",") for a in sys.argv[1:] if a.startswith(option + "=")), [])
    first, second = read(args[0]), read(args[1])
    original, found = first[1], below_file_name(first[1], without(second[1], named("--extra")))
    for o in original:
        o.shown = o.shown and o.name not in named("--hidden")
    numbered = as_named(original, found) if second[0].startswith("Blender") else 0
    report = Report()
    report.say("objects", [] if len(original) == len(found) else ["another count"], f"{len(original)} and {len(found)}")

    def paths(objects):
        out, count = {}, {}
        for i in range(len(objects)):
            p = path(objects, i)
            count[p] = count.get(p, 0) + 1
            out[f"{p}#{count[p]}"] = i
        return out

    a, b = paths(original), paths(found)
    missing = [f"only in the original: {p}" for p in a if p not in b] + [f"only in the read file: {p}" for p in b if p not in a]
    also = f", {numbered} of them numbered by Blender" if numbered else ""
    report.say("names and hierarchy", missing, f"{len(set(a) & set(b))} the same{also}")
    pairs = [(p, original[a[p]], found[b[p]]) for p in a if p in b]

    spans = [o.corners.reshape(-1, 3) for o in original if len(o.corners)]
    everything = np.concatenate(spans) if spans else np.zeros((1, 3))
    size = float(np.max(np.ptp(everything, axis=0)))
    near = max(PLACE, size * 5e-6)

    wrong, most = [], 0.0
    for p, x, y in pairs:
        d = float(np.linalg.norm(x.place - y.place))
        most = max(most, d)
        if d > near:
            wrong.append(f"{p}: {np.round(x.place, 4)} and {np.round(y.place, 4)}")
    report.say("position", wrong, f"at most {most:.2g} mm apart")
    wrong, most = [], 0.0
    for p, x, y in pairs:
        d = math.degrees(math.acos(max(-1.0, min(1.0, (np.trace(x.rotation.T @ y.rotation) - 1) / 2))))
        most = max(most, d)
        if d > ANGLE:
            wrong.append(f"{p}: {d:.3f} degrees apart")
    report.say("rotation", wrong, f"at most {most:.2g} degrees apart")
    wrong = [f"{p}: {x.scale} and {y.scale}" for p, x, y in pairs if np.abs(x.scale - y.scale).max() > 1e-4]
    report.say("scale", wrong, "of each object")

    shapes = [(p, x, y) for p, x, y in pairs if len(x.corners) or len(y.corners)]
    wrong, box = [], 0.0
    for p, x, y in shapes:
        if not len(x.corners) or not len(y.corners):
            wrong.append(f"{p}: only one has a mesh")
            continue
        (low, high), (other_low, other_high) = [(c.reshape(-1, 3).min(0), c.reshape(-1, 3).max(0)) for c in (x.corners, y.corners)]
        d = max(np.abs(low - other_low).max(), np.abs(high - other_high).max())
        box = max(box, float(d))
        if d > near:
            wrong.append(f"{p}: {np.round(high - low, 4)} and {np.round(other_high - other_low, 4)}")
    report.say("size", wrong, f"{len(shapes)} boxes, at most {box:.2g} mm apart")

    wrong, triangles, surfaces, uvs, bent, uv_far = [], 0, [], [], 0.0, 0.0
    recut = []  # polygons with the same corners and area, cut into other triangles
    looks = []
    for p, x, y in shapes:
        if len(x.corners) != len(y.corners):
            wrong.append(f"{p}: {len(x.corners)} and {len(y.corners)} triangles")
            continue
        triangles += len(x.corners)
        if abs(area(x.corners) - area(y.corners)) > 1e-4 * area(x.corners) or abs(volume(x.corners) - volume(y.corners)) > 1e-4 * abs(volume(x.corners)) + 1e-6:
            wrong.append(f"{p}: area {area(x.corners):.4f} and {area(y.corners):.4f}, volume {volume(x.corners):.4f} and {volume(y.corners):.4f}")
            continue
        # Triangles by their middles.
        index, far = closest(x.corners.mean(1), y.corners.mean(1))
        if far.max() > near:
            ends = [c.reshape(-1, 3) for c in (x.corners, y.corners)]
            apart = max(closest(*ends)[1].max(), closest(*ends[::-1])[1].max())
            if apart > near:
                wrong.append(f"{p}: a corner is {apart:.3g} mm away")
            else:
                recut.append(p)
            continue
        # Its corners may start at another one.
        other = y.corners[index]
        shift = np.stack([np.linalg.norm(x.corners - np.roll(other, -k, 1), axis=2).max(1) for k in range(3)])
        turned = shift.argmin(0)
        if shift.min(0).max() > near:
            wrong.append(f"{p}: a corner is {shift.min(0).max():.3g} mm away")
            continue
        rows = np.arange(len(index))[:, None], (np.arange(3)[None, :] + turned[:, None]) % 3
        if x.normals is not None and y.normals is not None:
            dots = np.clip((x.normals * y.normals[index][rows]).sum(2), -1, 1)
            angle = np.degrees(np.arccos(dots))
            # A corner of a sliver has no direction to speak of.
            solid = np.linalg.norm(np.cross(x.corners[:, 1] - x.corners[:, 0], x.corners[:, 2] - x.corners[:, 0]), axis=1) > near * near
            most = float(angle[solid].max()) if solid.any() else 0.0
            bent = max(bent, most)
            if most > 1.0:
                surfaces.append(f"{p}: a normal is {most:.2f} degrees off")
        if (x.uvs is None) != (y.uvs is None):
            uvs.append(f"{p}: only one has texture coordinates")
        elif x.uvs is not None:
            d = float(np.abs(x.uvs - y.uvs[index][rows]).max())
            uv_far = max(uv_far, d)
            if d > 1e-5:
                uvs.append(f"{p}: texture coordinates are {d:.3g} apart")
        for mine, his in zip(x.slots, [y.slots[i] for i in index]):
            if mine != his:
                looks.append(f"{p}: {mine} and {his}")
                break
    also = f"; cut into other triangles, so with normals and coordinates not compared: {', '.join(recut)}" if recut else ""
    report.say("mesh", wrong, f"{len(shapes)} meshes, {triangles} triangles in the same places{also}")
    report.say("normals", surfaces, f"at most {bent:.2g} degrees apart")
    report.say("texture coordinates", uvs, f"{sum(x.uvs is not None for _, x, _ in shapes)} meshes have them, at most {uv_far:.2g} apart")

    wrong, counted, far, weights = [], 0, 0.0, []
    for p, x, y in shapes:
        if x.keys is None or y.keys is None:
            continue
        if [k[0] for k in x.keys] != [k[0] for k in y.keys]:
            wrong.append(f"{p}: {[k[0] for k in x.keys]} and {[k[0] for k in y.keys]}")
            continue
        for (name, weight, mine), (_, other, his) in zip(x.keys, y.keys):
            counted += 1
            if abs(weight - other) > 1e-4:
                weights.append(f"{p}, {name}: {weight:.3g} and {other:.3g}")
            if not len(mine) or not len(his):
                if len(mine) != len(his):
                    wrong.append(f"{p}, {name}: moves {len(mine)} and {len(his)} points")
                continue
            # A place has a point for each normal and coordinate there in some programs, so both ways.
            for a, b in ((mine, his), (his, mine)):
                index, apart = closest(a[:, 0], b[:, 0])
                d = max(float(apart.max()), float(np.linalg.norm(a[:, 1] - b[index, 1], axis=1).max()))
                far = max(far, d)
                if d > near:
                    wrong.append(f"{p}, {name}: a point is moved {d:.3g} mm away from where it should be")
                    break
    if any(x.keys is not None and y.keys is not None for _, x, y in shapes):
        report.say("shape keys", wrong, f"{counted} of them, at most {far:.2g} mm apart")
        # Some programs show a model at rest whatever its file says, so this is told and not counted.
        report.lines += ["      shown at other weights: " + "; ".join(weights)] if weights else []

    values, used = [], {s for _, x, _ in shapes for s in x.slots if s}
    for name in sorted(used):
        x, y = first[2].get(name), second[2].get(name)
        if x is None or y is None:
            looks.append(f"{name}: {'not in the original' if x is None else 'not in the read file'}")
            continue
        for key in ("color", "opacity", "metallic", "roughness", "transmission", "emission"):
            if key in x and key in y:
                d = float(np.abs(np.array(x[key], float) - np.array(y[key], float)).max())
                if d > SHARE:
                    values.append(f"{name}: {key} {np.round(x[key], 4)} and {np.round(y[key], 4)}")
    report.say("materials", looks + values, f"{len(used)} in use")
    hidden = [f"{p}: {'shown' if y.shown else 'hidden'}" for p, x, y in pairs if x.shown != y.shown]
    report.say("shown", hidden, f"{sum(o.shown for o in found)} of {len(found)}")

    print(f"{args[0]} ({first[0]}) and {args[1]} ({second[0]}), {size:.1f} mm")
    print("\n".join(report.lines))
    print("the same" if not report.bad else f"{report.bad} differ")
    sys.exit(1 if report.bad else 0)


main()
