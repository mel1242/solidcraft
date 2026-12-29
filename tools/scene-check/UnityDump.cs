// Writes what Unity read from a model file, for compare.py. Put it in an `Editor` folder of a
// project, select the model in the Project window and choose Assets > Dump Model for SolidCraft; or
//
//     Unity -batchmode -quit -projectPath <project> -executeMethod UnityDump.Run -model Assets/model.fbx -out out.json
//
// Everything is written in Unity's own axes and metres; compare.py turns them.

using System;
using System.Collections.Generic;
using System.Globalization;
using System.IO;
using System.Text;
using UnityEditor;
using UnityEngine;

public static class UnityDump
{
    [MenuItem("Assets/Dump Model for SolidCraft")]
    static void Selected()
    {
        foreach (var guid in Selection.assetGUIDs)
        {
            var path = AssetDatabase.GUIDToAssetPath(guid);
            Dump(path, Path.ChangeExtension(Path.GetFullPath(path), null) + ".unity.json");
        }
    }

    public static void Run()
    {
        var args = new List<string>(Environment.GetCommandLineArgs());
        Dump(args[args.IndexOf("-model") + 1], args[args.IndexOf("-out") + 1]);
    }

    // Writes what Unity made of `asset`, a model or a prefab, to the file `output`.
    public static void Dump(string asset, string output)
    {
        AssetDatabase.ImportAsset(asset, ImportAssetOptions.ForceSynchronousImport);
        var root = AssetDatabase.LoadAssetAtPath<GameObject>(asset);
        if (root == null) throw new Exception(asset + " is no model");
        var materials = new List<Material>();
        var objects = new List<string>();
        foreach (var t in root.GetComponentsInChildren<Transform>(true))
        {
            var filter = t.GetComponent<MeshFilter>();
            var skinned = t.GetComponent<SkinnedMeshRenderer>();
            var mesh = filter != null ? filter.sharedMesh : skinned != null ? skinned.sharedMesh : null;
            var renderer = t.GetComponent<Renderer>();
            var shared = renderer != null ? renderer.sharedMaterials : new Material[0];
            foreach (var m in shared) if (m != null && !materials.Contains(m)) materials.Add(m);
            var shown = Active(t) && (renderer == null || renderer.enabled);
            var keys = new List<string>();
            for (var i = 0; mesh != null && i < mesh.blendShapeCount; i++)
                keys.Add(Shape(mesh, i, t.localToWorldMatrix, skinned != null ? skinned.GetBlendShapeWeight(i) : 0f));
            objects.Add(
                "{\"id\":" + t.GetInstanceID() + ",\"name\":" + Text(t.name)
                + ",\"parent\":" + (t.parent != null ? t.parent.GetInstanceID().ToString() : "null")
                + ",\"position\":" + List(t.localPosition.x, t.localPosition.y, t.localPosition.z)
                + ",\"rotation\":" + List(t.localRotation.x, t.localRotation.y, t.localRotation.z, t.localRotation.w)
                + ",\"scale\":" + List(t.localScale.x, t.localScale.y, t.localScale.z)
                + ",\"shown\":" + (shown ? "true" : "false")
                + ",\"mesh\":" + (mesh != null ? Text(mesh.name) : "null")
                + ",\"points\":" + (mesh != null ? mesh.vertexCount : 0)
                + ",\"shape_keys\":[" + string.Join(",", keys) + "]"
                + ",\"triangles\":[" + (mesh != null ? Triangles(mesh, t.localToWorldMatrix, shared) : "") + "]}");
        }
        var looks = new List<string>();
        foreach (var m in materials) looks.Add(Look(m));
        File.WriteAllText(output,
            "{\"program\":" + Text("Unity " + Application.unityVersion) + ",\"frame\":\"unity\",\"objects\":["
            + string.Join(",\n", objects) + "],\"materials\":[" + string.Join(",\n", looks) + "]}");
        Debug.Log(output + ": " + objects.Count + " objects, " + looks.Count + " materials");
    }

    // An asset is in no scene, so whether it would be active there is worked out from its parents.
    static bool Active(Transform t)
    {
        for (; t != null; t = t.parent) if (!t.gameObject.activeSelf) return false;
        return true;
    }

    // A blend shape: its weight as the object shows it, and each place it moves with how far, in the
    // world, at full weight.
    static string Shape(Mesh mesh, int shape, Matrix4x4 world, float weight)
    {
        var points = mesh.vertices;
        var moves = new Vector3[mesh.vertexCount];
        mesh.GetBlendShapeFrameVertices(shape, mesh.GetBlendShapeFrameCount(shape) - 1, moves, null, null);
        var text = new List<string>();
        for (var i = 0; i < moves.Length; i++)
        {
            if (moves[i] == Vector3.zero) continue;
            var place = world.MultiplyPoint3x4(points[i]);
            var move = world.MultiplyVector(moves[i]);
            text.Add("[" + List(place.x, place.y, place.z) + "," + List(move.x, move.y, move.z) + "]");
        }
        return "{\"name\":" + Text(mesh.GetBlendShapeName(shape)) + ",\"weight\":" + Number(weight / 100f)
            + ",\"moved\":[" + string.Join(",", text) + "]}";
    }

    static string Triangles(Mesh mesh, Matrix4x4 world, Material[] shared)
    {
        var points = mesh.vertices;
        var normals = mesh.normals;
        var uvs = mesh.uv;
        var turn = world.inverse.transpose;
        var text = new List<string>();
        for (var sub = 0; sub < mesh.subMeshCount; sub++)
        {
            var name = sub < shared.Length && shared[sub] != null ? Text(shared[sub].name) : "null";
            var index = mesh.GetTriangles(sub);
            for (var i = 0; i + 2 < index.Length; i += 3)
            {
                var corners = new string[3];
                for (var k = 0; k < 3; k++)
                {
                    // Unity's axes are mirrored, so its triangles run the other way round.
                    var at = index[i + 2 - k];
                    var place = world.MultiplyPoint3x4(points[at]);
                    var normal = normals.Length > at ? turn.MultiplyVector(normals[at]).normalized : Vector3.zero;
                    var uv = uvs.Length > at ? List(uvs[at].x, uvs[at].y) : "null";
                    corners[k] = "[" + List(place.x, place.y, place.z) + "," + List(normal.x, normal.y, normal.z) + "," + uv + "]";
                }
                text.Add("[[" + string.Join(",", corners) + "]," + name + "]");
            }
        }
        return string.Join(",", text);
    }

    // The Built-in Standard shader's names, then the ones of URP's Lit.
    static string Look(Material m)
    {
        var color = Color(m, "_Color", "_BaseColor", UnityEngine.Color.white);
        var glow = m.IsKeywordEnabled("_EMISSION") ? Color(m, "_EmissionColor", null, UnityEngine.Color.black) : UnityEngine.Color.black;
        var smooth = Number(m, "_Glossiness", "_Smoothness", 0f);
        var map = m.HasProperty("_MainTex") ? m.GetTexture("_MainTex") : m.HasProperty("_BaseMap") ? m.GetTexture("_BaseMap") : null;
        color = color.linear;
        return "{\"name\":" + Text(m.name) + ",\"shader\":" + Text(m.shader.name)
            + ",\"color\":" + List(color.r, color.g, color.b) + ",\"opacity\":" + Number(color.a)
            + ",\"metallic\":" + Number(Number(m, "_Metallic", null, 0f)) + ",\"roughness\":" + Number(1f - smooth)
            + ",\"emission\":" + List(glow.r, glow.g, glow.b)
            + ",\"image\":" + (map != null ? Text(map.name) : "null") + "}";
    }

    static Color Color(Material m, string first, string second, Color otherwise)
    {
        if (m.HasProperty(first)) return m.GetColor(first);
        return second != null && m.HasProperty(second) ? m.GetColor(second) : otherwise;
    }

    static float Number(Material m, string first, string second, float otherwise)
    {
        if (m.HasProperty(first)) return m.GetFloat(first);
        return second != null && m.HasProperty(second) ? m.GetFloat(second) : otherwise;
    }

    static string Number(float value)
    {
        return value.ToString("R", CultureInfo.InvariantCulture);
    }

    static string List(params float[] values)
    {
        return "[" + string.Join(",", Array.ConvertAll(values, value => Number(value))) + "]";
    }

    static string Text(string value)
    {
        var text = new StringBuilder("\"");
        foreach (var c in value)
        {
            if (c == '"' || c == '\\') text.Append('\\').Append(c);
            else if (c < ' ') text.Append("\\u").Append(((int)c).ToString("x4"));
            else text.Append(c);
        }
        return text.Append('"').ToString();
    }
}
