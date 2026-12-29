"""Writes what Blender read from a scene file, for compare.py.

    blender -b -P blender_dump.py -- model.fbx out.json [legacy|new]
    python blender_dump.py -- model.fbx out.json [legacy|new]     (with the bpy package)

`legacy` is the FBX importer Blender 4.5 opens a dropped file with, `new` the C++ one beside it.
Lengths are written in millimetres and the axes are Blender's own (Z up).
"""

import json
import os
import sys

import bpy
import mathutils

MM = 1000.0


def load(path, importer):
    bpy.ops.wm.read_factory_settings(use_empty=True)
    if path.lower().endswith(".blend"):
        bpy.ops.wm.open_mainfile(filepath=path)
    elif importer == "new":
        bpy.ops.wm.fbx_import(filepath=path)
    else:
        try:
            bpy.ops.preferences.addon_enable(module="io_scene_fbx")
        except Exception:  # Already on.
            pass
        bpy.ops.import_scene.fbx(filepath=path)


def shader(material):
    out = {"name": material.name, "image": None}
    tree = material.node_tree
    node = next((n for n in tree.nodes if n.type == "BSDF_PRINCIPLED"), None) if tree else None
    if node is None:
        return out
    value = lambda name: node.inputs[name].default_value
    strength = value("Emission Strength")
    out.update(
        color=list(value("Base Color"))[:3],
        opacity=value("Alpha"),
        transmission=value("Transmission Weight"),
        metallic=value("Metallic"),
        roughness=value("Roughness"),
        ior=value("IOR"),
        emission=[c * strength for c in list(value("Emission Color"))[:3]],
    )
    for link in tree.links:
        if link.to_node == node and link.to_socket.name == "Base Color" and link.from_node.type == "TEX_IMAGE":
            image = link.from_node.image
            out["image"] = {"name": image.name, "size": list(image.size)} if image else None
    return out


def triangles(object):
    """Each triangle of the object in the world: its corners' places, normals, UVs and material."""
    mesh = object.data
    mesh.calc_loop_triangles()
    world = object.matrix_world
    turn = world.to_3x3().inverted_safe().transposed()
    normals = [turn @ mathutils.Vector(n.vector) for n in mesh.corner_normals]
    uv = mesh.uv_layers.active.data if mesh.uv_layers.active else None
    out = []
    for triangle in mesh.loop_triangles:
        corners = []
        for loop in triangle.loops:
            place = world @ mesh.vertices[mesh.loops[loop].vertex_index].co
            normal = normals[loop].normalized()
            corners.append([[c * MM for c in place], list(normal), list(uv[loop].uv) if uv else None])
        slot = object.material_slots[triangle.material_index] if triangle.material_index < len(object.material_slots) else None
        out.append([corners, slot.material.name if slot and slot.material else None])
    return out


def shape_keys(object):
    """Each shape key: its weight, and each point it moves with how far, in the world, at full weight."""
    if object.type != "MESH" or not object.data.shape_keys:
        return []
    world = object.matrix_world
    turn = world.to_3x3()
    out = []
    for key in object.data.shape_keys.key_blocks[1:]:
        moved = []
        for point, start, end in zip(object.data.vertices, key.relative_key.data, key.data):
            if (move := end.co - start.co).length > 0:
                moved.append([[c * MM for c in world @ point.co], [c * MM for c in turn @ move]])
        out.append({"name": key.name, "weight": key.value, "moved": moved})
    return out


def main():
    args = sys.argv[sys.argv.index("--") + 1 :]
    path, out = args[0], args[1]
    load(os.path.abspath(path), args[2] if len(args) > 2 else "legacy")
    shown = {o.name: not o.hide_get() and not o.hide_viewport for o in bpy.context.scene.objects}
    # Blender works out where an object is only while it is shown.
    for object in bpy.context.scene.objects:
        object.hide_set(False)
        object.hide_viewport = False
    bpy.context.view_layer.update()
    objects = []
    for object in bpy.context.scene.objects:
        place, turn, scale = object.matrix_local.decompose()
        objects.append(
            {
                "name": object.name,
                "parent": object.parent.name if object.parent else None,
                "position": [c * MM for c in place],
                "rotation": list(turn),
                "scale": list(scale),
                "shown": shown[object.name],
                "mesh": object.data.name if object.type == "MESH" else None,
                "points": len(object.data.vertices) if object.type == "MESH" else 0,
                "shape_keys": shape_keys(object),
                "triangles": triangles(object) if object.type == "MESH" else [],
            }
        )
    materials = [shader(m) for m in bpy.data.materials if m.users]
    with open(out, "w", encoding="utf-8") as file:
        json.dump({"program": f"Blender {bpy.app.version_string}", "objects": objects, "materials": materials}, file)
    print(f"{out}: {len(objects)} objects, {len(materials)} materials")


main()
