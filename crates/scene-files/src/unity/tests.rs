use std::collections::HashMap;

use super::hash::{file_id, xxh64};
use super::*;
use crate::tests::{Loss, hostile, same, sample};
use crate::*;

/// XXH64's published test values, and ids seen in the references of Unity scenes to a model named
/// `Cube` and to a model's root.
#[test]
fn ids_are_the_ones_unity_gives() {
    assert_eq!(xxh64(b"", 0), 0xef46_db37_51d8_e999);
    assert_eq!(xxh64(b"abc", 0), 0x44bc_2cf5_ad77_0999);
    assert_eq!(file_id("Mesh", "Cube", 0), -5_495_902_117_074_765_545);
    assert_eq!(file_id("GameObject", "//RootNode/root", 0), 919_132_149_155_446_097);
}

#[test]
fn a_scene_comes_back_from_a_package() {
    let scene = sample();
    for pipeline in [Pipeline::BuiltIn, Pipeline::Universal] {
        let options = Options { pipeline, ..Default::default() };
        let (bytes, notes) = write_package(&scene, &options).unwrap();
        assert_eq!(notes.len(), 1, "only layers are lost: {notes:?}");
        let read = read_package(&bytes, None).unwrap();
        same(&read, &named(scene.clone()), Loss { layers: true, root: true });
        assert_eq!(write_package(&scene, &options).unwrap().0, bytes, "the same scene gives the same file");
    }
}

/// Unity's materials have no name for a UV layer.
fn named(mut scene: Scene) -> Scene {
    for map in scene.materials.iter_mut().flat_map(|m| m.maps.values_mut()) {
        map.uv = None;
    }
    scene
}

#[test]
fn a_scene_comes_back_from_a_project_with_its_layers() {
    for editor in Editor::ALL {
        let (files, notes) = write_project(&sample(), &Options { editor, ..Default::default() }).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        let files: HashMap<String, Vec<u8>> = files.into_iter().collect();
        let version = String::from_utf8(files["ProjectSettings/ProjectVersion.txt"].clone()).unwrap();
        assert_eq!(version, format!("m_EditorVersion: {}\n", editor.version()));
        serde_json::from_slice::<serde_json::Value>(&files["Packages/manifest.json"]).unwrap();
        let list: Vec<String> = files.keys().cloned().collect();
        let mut load = |name: &str| files.get(name).cloned().ok_or_else(|| name.to_string());
        let read = Project::open(&list, &mut load).unwrap().read(None).unwrap();
        same(&read, &named(sample()), Loss { layers: false, root: true });
    }
    let universal = Options { pipeline: Pipeline::Universal, ..Default::default() };
    assert!(write_project(&sample(), &universal).is_err());
}

const GUID: [&str; 4] =
    ["11111111111111111111111111111111", "22222222222222222222222222222222", "33333333333333333333333333333333", "44444444444444444444444444444444"];

fn read_package(bytes: &[u8], only: Option<&str>) -> Result<Scene> {
    let files = package_files(bytes)?;
    let list: Vec<String> = files.keys().cloned().collect();
    Project::open(&list, &mut |path: &str| files.get(path).cloned().ok_or_else(|| path.to_string()))?.read(only)
}

/// A project of these assets, each with a `.meta` file that names its GUID.
fn project(assets: &[(&str, &str)], only: Option<&str>) -> Result<Scene> {
    with_project(assets, |project| project.read(only))
}

fn with_project<T>(assets: &[(&str, &str)], act: impl FnOnce(&mut Project<'_>) -> Result<T>) -> Result<T> {
    let mut files: HashMap<String, Vec<u8>> = HashMap::new();
    for (i, (path, text)) in assets.iter().enumerate() {
        files.insert(path.to_string(), text.as_bytes().to_vec());
        files.insert(format!("{path}.meta"), format!("fileFormatVersion: 2\nguid: {}\n", GUID[i]).into_bytes());
    }
    let list: Vec<String> = files.keys().cloned().collect();
    let mut load = |name: &str| files.get(name).cloned().ok_or_else(|| name.to_string());
    act(&mut Project::open(&list, &mut load)?)
}

/// A cube of 1 m, 2 to the right of its parent and 3 up, twice as large.
const PREFAB: &str = "%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &100
GameObject:
  m_Component:
  - component: {fileID: 101}
  m_Layer: 5
  m_Name: Crate
  m_IsActive: 1
--- !u!4 &101
Transform:
  m_GameObject: {fileID: 100}
  m_LocalRotation: {x: 0, y: 0, z: 0, w: 1}
  m_LocalPosition: {x: 2, y: 3, z: 0}
  m_LocalScale: {x: 2, y: 2, z: 2}
  m_Father: {fileID: 0}
--- !u!33 &102
MeshFilter:
  m_GameObject: {fileID: 100}
  m_Mesh: {fileID: 10202, guid: 0000000000000000e000000000000000, type: 0}
--- !u!23 &103
MeshRenderer:
  m_GameObject: {fileID: 100}
  m_Enabled: 1
  m_Materials:
  - {fileID: 2100000, guid: 22222222222222222222222222222222, type: 2}
";

const MAT: &str = "%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!21 &2100000
Material:
  m_Name: \"\\u8D64 \\\"a\\\"\"
  m_ValidKeywords: []
  m_CustomRenderQueue: -1
  m_SavedProperties:
    serializedVersion: 3
    m_TexEnvs:
    - _MainTex:
        m_Texture: {fileID: 0}
        m_Scale: {x: 1, y: 1}
        m_Offset: {x: 0, y: 0}
    m_Floats:
    - _Glossiness: 0.75
    - _Metallic: 1
    - _Mode: 3
    m_Colors:
    - _Color: {r: 1, g: 0, b: 0, a: 0.5}
    - _EmissionColor: {r: 1, g: 1, b: 1, a: 1}
";

/// The prefab placed in another at (0, 0, 4), moved up from 3 to 5, renamed and in no layer; Unity
/// breaks a long line after a comma.
const PLACED: &str = "%YAML 1.1
%TAG !u! tag:unity3d.com,2011:
--- !u!1 &200
GameObject:
  m_Name: Room
  m_IsActive: 1
--- !u!4 &201
Transform:
  m_GameObject: {fileID: 200}
  m_LocalRotation: {x: 0, y: 0, z: 0, w: 1}
  m_LocalPosition: {x: 0, y: 0, z: 4}
  m_LocalScale: {x: 1, y: 1, z: 1}
  m_Father: {fileID: 0}
--- !u!1001 &300
PrefabInstance:
  m_Modification:
    m_TransformParent: {fileID: 201}
    m_Modifications:
    - target: {fileID: 101, guid: 11111111111111111111111111111111,
        type: 3}
      propertyPath: m_LocalPosition.y
      value: 5
      objectReference: {fileID: 0}
    - target: {fileID: 100, guid: 11111111111111111111111111111111, type: 3}
      propertyPath: m_Name
      value: Box
      objectReference: {fileID: 0}
    - target: {fileID: 100, guid: 11111111111111111111111111111111, type: 3}
      propertyPath: m_Layer
      value: 0
      objectReference: {fileID: 0}
  m_SourcePrefab: {fileID: 100100000, guid: 11111111111111111111111111111111, type: 3}
--- !u!4 &301 stripped
Transform:
  m_CorrespondingSourceObject: {fileID: 101, guid: 11111111111111111111111111111111, type: 3}
  m_PrefabInstance: {fileID: 300}
--- !u!1 &400
GameObject:
  m_Name: Lid
  m_IsActive: 0
--- !u!4 &401
Transform:
  m_GameObject: {fileID: 400}
  m_LocalRotation: {x: 0, y: 0, z: 0, w: 1}
  m_LocalPosition: {x: 0, y: 1, z: 0}
  m_LocalScale: {x: 1, y: 1, z: 1}
  m_Father: {fileID: 301}
";

fn center(scene: &Scene, node: usize) -> [f64; 3] {
    let m = scene.worlds()[node];
    [m[3][0], m[3][1], m[3][2]].map(f64::round)
}

#[test]
fn a_prefab_shows_its_cube_where_unity_does() {
    let scene = project(&[("Assets/Crate.prefab", PREFAB), ("Assets/Red.mat", MAT)], None).unwrap();
    // X is mirrored, up is Y there and Z here, and the front is the other way.
    assert_eq!(center(&scene, 0), [-2000.0, 0.0, 3000.0]);
    let mesh = &scene.meshes[0];
    assert_eq!((mesh.points.len(), mesh.face_count()), (8, 6));
    let world = scene.worlds()[0];
    let points: Vec<[f64; 3]> = mesh.points.iter().map(|p| cad_geom::affine::apply_point(&world, *p)).collect();
    let volume: f64 = mesh
        .faces()
        .map(|f| {
            let [a, b, c, d] = [0, 1, 2, 3].map(|k| points[mesh.corners[f.start + k] as usize]);
            cad_geom::vector::triple_product(a, b, c) + cad_geom::vector::triple_product(a, c, d)
        })
        .sum::<f64>()
        / 6.0;
    // Two metres a side, with its faces outwards.
    assert!((volume - 8e9).abs() < 1.0, "{volume}");
    let m = &scene.materials[0];
    assert_eq!((m.name.as_str(), m.color, m.opacity, m.metallic, m.roughness), ("赤 \"a\"", [1.0, 0.0, 0.0], 0.5, 1.0, 0.25));
    assert_eq!(m.emission, [0.0; 3], "its light is off");
    assert_eq!(scene.layers.iter().map(|l| l.name.as_str()).collect::<Vec<_>>(), ["UI"]);
}

#[test]
fn a_placed_prefab_has_its_changes_and_what_hangs_from_it() {
    let assets = [("Assets/Crate.prefab", PREFAB), ("Assets/Red.mat", MAT), ("Assets/Room.prefab", PLACED)];
    // The room uses the crate, so the crate is not read on its own as well.
    let scene = project(&assets, None).unwrap();
    let names: Vec<_> = scene.nodes.iter().map(|n| (n.name.as_str(), n.parent, n.visible)).collect();
    assert_eq!(names, [("Room", None, true), ("Box", Some(0), true), ("Lid", Some(1), false)]);
    assert_eq!(center(&scene, 1), [-2000.0, -4000.0, 5000.0]);
    // One up in a crate twice as large.
    assert_eq!(center(&scene, 2), [-2000.0, -4000.0, 7000.0]);
    assert!(scene.layers.is_empty(), "all in Unity's default layer: {:?}", scene.layers);
    let one = project(&assets, Some("Crate.prefab")).unwrap();
    assert_eq!(one.nodes.len(), 1);
    assert!(project(&assets, Some("Missing.prefab")).unwrap_err().to_string().contains("Missing.prefab"));
}

/// A crate whose renderer is off, and whose lid is seen all the same.
#[test]
fn a_renderer_that_is_off_hides_its_own_shape_only() {
    let lid = PREFAB
        .split_once("--- !u!1 &100")
        .map(|(_, rest)| format!("--- !u!1 &100{rest}").replace("&10", "&50").replace("fileID: 10", "fileID: 50"))
        .unwrap()
        .replace("fileID: 50202", "fileID: 10202")
        .replace("m_Father: {fileID: 0}", "m_Father: {fileID: 101}")
        .replace("Crate", "Lid");
    let text = format!("{}{lid}", PREFAB.replace("m_Enabled: 1", "m_Enabled: 0"));
    let scene = project(&[("Assets/Crate.prefab", &text), ("Assets/Red.mat", MAT)], None).unwrap();
    assert_eq!(scene.nodes.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["Crate", "Lid"]);
    assert_eq!(scene.shown(), [false, true]);
    // The same in the files written, and what is off with all below it, and what a layer hides.
    let (scene, seen) = crate::tests::hiding();
    let read = read_package(&write_package(&scene, &Options::default()).unwrap().0, None).unwrap();
    for (name, seen) in seen {
        let at = read.nodes.iter().position(|n| n.name == name).unwrap();
        assert_eq!(read.shown()[at], seen, "{name}");
    }
}

/// Three objects that show one mesh: with a weight of its own, with the mesh's, and as the first.
#[test]
fn each_object_keeps_its_own_weights() {
    let face = |id: u32, weights: &str| {
        format!(
            "--- !u!1 &{id}00\nGameObject:\n  m_Name: Face{id}\n  m_IsActive: 1\n--- !u!4 &{id}01\nTransform:\n  m_GameObject: {{fileID: {id}00}}\n  m_Father: {{fileID: 0}}\n--- !u!137 &{id}02\nSkinnedMeshRenderer:\n  m_GameObject: {{fileID: {id}00}}\n  m_Mesh: {{fileID: 4300000, guid: 22222222222222222222222222222222, type: 2}}\n  m_BlendShapeWeights:{weights}\n"
        )
    };
    let text = ["%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n".into(), face(1, "\n  - 50"), face(2, " []"), face(3, "\n  - 50")].concat();
    let scene = project(&[("Assets/Faces.prefab", &text), ("Assets/Fin.asset", &fin())], None).unwrap();
    let weight = |node: usize| scene.meshes[scene.nodes[node].mesh.unwrap()].keys[0].weight;
    assert_eq!([0, 1, 2].map(weight), [0.5, 0.0, 0.5]);
    assert_eq!((scene.meshes.len(), scene.nodes[0].mesh), (2, scene.nodes[2].mesh));
}

/// The model of a package, as Unity gets it, has names it can tell apart and a box round all it
/// shows.
#[test]
fn a_package_has_a_file_for_each_material_and_a_box_round_every_pose() {
    let mut scene = sample();
    let long = "Paint ".repeat(40);
    scene.materials.iter_mut().for_each(|m| m.name = long.clone());
    // Both keys at once move the last corner further than either: 100 + 50 + 12.5.
    scene.meshes[0].keys.iter_mut().for_each(|k| k.weight = 1.0);
    let files = package_files(&write_package(&scene, &Options::default()).unwrap().0).unwrap();
    let materials: Vec<&String> = files.keys().filter(|f| f.ends_with(".mat")).collect();
    assert_eq!(materials.len(), 3, "{materials:?}");
    assert!(materials.iter().any(|m| m.ends_with(".002.mat")) && materials.iter().all(|m| m.rsplit('/').next().unwrap().len() < 250));
    let prefab = files.iter().find(|(f, _)| f.ends_with(".prefab")).map(|(_, b)| String::from_utf8(b.clone()).unwrap()).unwrap();
    let number = |line: &str| -> f64 {
        let line = prefab.lines().map(str::trim).find(|l| l.starts_with(line)).unwrap();
        line.split_once("x: ").unwrap().1.split_once(',').unwrap().0.parse().unwrap()
    };
    // In metres, with X mirrored.
    let (center, half) = (number("m_Center"), number("m_Extent"));
    assert!((center - half + 0.1625).abs() < 1e-9 && (center + half - 0.1).abs() < 1e-9, "{center} {half}");
}

/// A model names its image from its own folder, and gets none from outside the project.
#[test]
fn a_model_finds_its_images_in_the_project_only() {
    let mut scene = sample();
    scene.textures.truncate(1);
    scene.materials[0].maps.remove(&Channel::Normal);
    scene.textures[0].file = "Checker.png".into();
    let (blend, _) = blend::write(&scene).unwrap();
    let packed = blend::read(&blend, &mut crate::tests::nothing).unwrap();
    assert!(!packed.textures[0].bytes.is_empty(), "packed in the file");
    // An FBX file that has no image in it, only paths of the same length.
    let mut empty = scene.clone();
    empty.textures[0].bytes = Vec::new().into();
    for (path, found) in [("../Art/a.png", true), ("../../../a.png", false), ("/etc/passwd.x", false)] {
        empty.textures[0].file = "x".repeat(path.len() - 4) + ".png";
        let (fbx, _) = fbx::write(&empty, &fbx::Options::default()).unwrap();
        let from = empty.textures[0].file.as_bytes();
        let mut fbx = fbx;
        for at in 0..fbx.len() - from.len() {
            if &fbx[at..at + from.len()] == from {
                fbx[at..at + from.len()].copy_from_slice(path.as_bytes());
            }
        }
        let files: HashMap<String, Vec<u8>> = [
            ("Assets/Models/Box.fbx", fbx),
            ("Assets/Models/Box.fbx.meta", format!("fileFormatVersion: 2\nguid: {}\n", GUID[0]).into_bytes()),
            ("Assets/Art/a.png", crate::tests::PNG.to_vec()),
        ]
        .map(|(path, bytes)| (path.to_string(), bytes))
        .into();
        let mut asked = Vec::new();
        let list: Vec<String> = files.keys().cloned().collect();
        let mut load = |name: &str| {
            asked.push(name.to_string());
            files.get(name).cloned().ok_or_else(|| name.to_string())
        };
        let read = Project::open(&list, &mut load).unwrap().read(None).unwrap();
        assert_eq!(!read.textures[0].bytes.is_empty(), found, "{path}: {:?}", read.notes);
        assert!(asked.iter().all(|name| !name.contains("..") && !name.starts_with('/')), "{asked:?}");
    }
}

/// A scene with the crate, a lamp with no shape and a shelf that holds the crate again.
fn street() -> String {
    let object = |id: u32, name: &str, father: u32| {
        format!(
            "--- !u!1 &{id}00\nGameObject:\n  m_Name: {name}\n  m_IsActive: 1\n--- !u!4 &{id}01\nTransform:\n  m_GameObject: {{fileID: {id}00}}\n  m_LocalRotation: {{x: 0, y: 0, z: 0, w: 1}}\n  m_LocalPosition: {{x: 0, y: 1, z: 0}}\n  m_LocalScale: {{x: 1, y: 1, z: 1}}\n  m_Father: {{fileID: {father}}}\n"
        )
    };
    let crate_in = |id: u32, father: u32| {
        format!(
            "--- !u!1001 &{id}00\nPrefabInstance:\n  m_Modification:\n    m_TransformParent: {{fileID: {father}}}\n    m_Modifications: []\n  m_SourcePrefab: {{fileID: 100100000, guid: 11111111111111111111111111111111, type: 3}}\n"
        )
    };
    let parts = [object(5, "Lamp", 0), object(6, "Hall", 0), object(7, "Shelf", 601), crate_in(8, 701), crate_in(9, 0)];
    format!("%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n{}", parts.concat())
}

#[test]
fn models_are_chosen_from_the_files_and_from_the_hierarchy() {
    let street = street();
    let settings = "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!114 &11400000\nMonoBehaviour:\n  m_Name: Settings\n";
    let assets =
        [("Assets/Crate.prefab", PREFAB), ("Assets/Red.mat", MAT), ("Assets/Street.unity", street.as_str()), ("Assets/Settings.asset", settings)];
    let listed = with_project(&assets, |p| Ok(p.assets())).unwrap();
    let listed: Vec<_> = listed.iter().map(|a| (a.path.as_str(), a.kind, a.used)).collect();
    assert_eq!(listed, [("Assets/Crate.prefab", AssetKind::Prefab, false), ("Assets/Street.unity", AssetKind::Scene, false)]);

    let objects = with_project(&assets, |p| p.hierarchy("Street.unity")).unwrap();
    let at = |name: &str| objects.iter().position(|o| o.name == name).unwrap();
    assert_eq!(objects.len(), 5, "{objects:?}");
    let (hall, shelf) = (at("Hall"), at("Shelf"));
    assert_eq!((objects[shelf].parent, objects[shelf].mesh), (Some(hall), false));
    let held = objects.iter().position(|o| o.parent == Some(shelf)).unwrap();
    assert_eq!((objects[held].name.as_str(), objects[held].mesh), ("Crate", true));

    // An object keeps its place in the scene: 1 up in each of two others, and 3 up itself.
    let read = |object| with_project(&assets, |p| p.read_model(&Model { asset: "Street.unity".into(), object }));
    let one = read(Some(shelf)).unwrap();
    assert_eq!(one.name, "Shelf");
    assert_eq!(one.nodes.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(), ["Hall", "Shelf", "Crate"]);
    assert_eq!(center(&one, 2), [-2000.0, 0.0, 5000.0]);
    assert_eq!(read(None).unwrap().nodes.len(), 5);
    assert!(read(Some(at("Lamp"))).is_err(), "it has no shape");
    let off = street.replace("m_Name: Shelf\n  m_IsActive: 1", "m_Name: Shelf\n  m_IsActive: 0");
    let assets_off = [("Assets/Crate.prefab", PREFAB), ("Assets/Red.mat", MAT), ("Assets/Street.unity", off.as_str())];
    let shelf_off = with_project(&assets_off, |p| p.read_model(&Model { asset: "Street.unity".into(), object: Some(shelf) })).unwrap();
    assert!(shelf_off.shown().iter().all(|shown| *shown), "an object that is off shows when it is chosen");
    assert!(read(Some(99)).unwrap_err().to_string().contains("99"));
    // Without a choice the prefab comes before the scene that shows it.
    assert_eq!(project(&assets, None).unwrap().name, "Crate");
    // A scene alone is read.
    assert_eq!(project(&assets[1..], None).err().map(|e| e.to_string().contains("no mesh")), Some(true), "its crate is not there");
}

/// A triangle in the buffers of a mesh asset: positions and texture coordinates as 32-bit numbers,
/// 16-bit indices, and a blend shape.
fn fin() -> String {
    let vertices: [[f32; 5]; 3] = [[0.0, 0.0, 0.0, 0.0, 0.0], [0.0, 2.0, 0.0, 0.0, 1.0], [1.0, 0.0, 0.0, 1.0, 0.0]];
    let hex = |bytes: Vec<u8>| bytes.iter().map(|b| format!("{b:02x}")).collect::<String>();
    let data = hex(vertices.as_flattened().iter().flat_map(|v| v.to_le_bytes()).collect());
    let none = "    - stream: 0\n      offset: 0\n      format: 0\n      dimension: 0\n";
    format!(
        "%YAML 1.1\n%TAG !u! tag:unity3d.com,2011:\n--- !u!43 &4300000\nMesh:\n  m_Name: Fin\n  m_SubMeshes:\n  - serializedVersion: 2\n    firstByte: 0\n    indexCount: 3\n    topology: 0\n    baseVertex: 0\n    firstVertex: 0\n    vertexCount: 3\n  m_Shapes:\n    vertices:\n    - vertex: {{x: 0, y: 0.5, z: 0}}\n      normal: {{x: 0, y: 0, z: 0}}\n      tangent: {{x: 0, y: 0, z: 0}}\n      index: 1\n    shapes:\n    - firstVertex: 0\n      vertexCount: 1\n      hasNormals: 0\n      hasTangents: 0\n    channels:\n    - name: Grow\n      nameHash: 1\n      frameIndex: 0\n      frameCount: 1\n    fullWeights:\n    - 100\n  m_MeshCompression: 0\n  m_IndexFormat: 0\n  m_IndexBuffer: 000001000200\n  m_VertexData:\n    serializedVersion: 3\n    m_VertexCount: 3\n    m_Channels:\n    - stream: 0\n      offset: 0\n      format: 0\n      dimension: 3\n{}    - stream: 0\n      offset: 12\n      format: 0\n      dimension: 2\n    m_DataSize: 60\n    _typelessdata: {data}\n",
        none.repeat(3)
    )
}

#[test]
fn a_mesh_asset_is_read_from_its_buffers() {
    let text = fin();
    let scene = project(&[("Assets/Fin.asset", &text)], None).unwrap();
    let mesh = &scene.meshes[0];
    let shown: Vec<[f64; 3]> = mesh.corners.iter().map(|&p| mesh.points[p as usize].map(|v| v + 0.0)).collect();
    // Mirrored, so turned over.
    assert_eq!(shown, [[-1000.0, 0.0, 0.0], [0.0, 0.0, 2000.0], [0.0, 0.0, 0.0]]);
    assert_eq!(mesh.uvs[0].coords, [[1.0, 0.0], [0.0, 1.0], [0.0, 0.0]]);
    assert_eq!((mesh.keys[0].name.as_str(), mesh.keys[0].offsets[0].1.map(|v| v + 0.0)), ("Grow", [0.0, 0.0, 500.0]));
    // Numbers that say more than there is, or than a computer holds.
    let whole = format!("indexCount: {}", usize::MAX);
    let parts = format!("{}    vertexCount: 3\n", "    vertexCount: 3\n  - firstByte: 0\n    indexCount: 3\n    topology: 0\n".repeat(2));
    for (from, to) in [
        ("m_MeshCompression: 0", "m_MeshCompression: 2"),
        ("frameIndex: 0", "frameIndex: 18446744073709551615"),
        ("frameIndex: 0", "frameIndex: 7"),
        ("firstVertex: 0\n      vertexCount: 1", "firstVertex: 18446744073709551615\n      vertexCount: 1"),
        ("indexCount: 3", whole.as_str()),
        ("      dimension: 3", "      dimension: 3\n    - stream: 0\n      offset: 18446744073709551600\n      format: 0\n      dimension: 3"),
    ] {
        assert!(text.contains(from), "{from}");
        assert!(project(&[("Assets/Fin.asset", &text.replacen(from, to, 1))], None).is_err(), "{to}");
    }
    let several = project(&[("Assets/Fin.asset", &text.replacen("    vertexCount: 3\n", &parts, 1))], None).unwrap();
    assert_eq!(several.meshes[0].face_count(), 3, "parts that share their indices");
}

/// A value may go on over very many lines, each of which is looked at once.
#[test]
fn a_long_value_is_read_to_its_end() {
    let count = 200_000;
    let text = format!("a: [{}0]\nb: \"x\\\n  y\"\nc: 'it''s\n  it'\nd: 1", "0,\n  ".repeat(count));
    let yaml = super::yaml::parse(&text).unwrap();
    assert_eq!(yaml.get("a").list().len(), count + 1);
    assert_eq!([yaml.get("c").text(), yaml.get("d").text()], ["it's it", "1"]);
}

#[test]
fn hostile_unity_files_never_panic() {
    // The packing is checked by its sum, so the assets inside are changed one by one.
    let (bytes, _) = write_package(&sample(), &Options::default()).unwrap();
    for at in (0..bytes.len()).step_by((bytes.len() / 100).max(1)) {
        assert!(read_package(&bytes[..at], None).is_err());
    }
    hostile(PREFAB.as_bytes(), |b| project(&[("Assets/Crate.prefab", &String::from_utf8_lossy(b)), ("Assets/Red.mat", MAT)], None));
    hostile(PLACED.as_bytes(), |b| {
        project(&[("Assets/Crate.prefab", PREFAB), ("Assets/Red.mat", MAT), ("Assets/Room.prefab", &String::from_utf8_lossy(b))], Some("Room.prefab"))
    });
    // A prefab that places itself.
    let looped = PLACED.replace("11111111111111111111111111111111", "33333333333333333333333333333333");
    let assets = [("Assets/Crate.prefab", PREFAB), ("Assets/Red.mat", MAT), ("Assets/Room.prefab", looped.as_str())];
    assert!(project(&assets, Some("Room.prefab")).is_err());
    for odd in ["- - - -", "a: {b: ]", "a: [}", "a: \"\\", "a:\n- b\n c: d", "{", "? x", "a: 'b"] {
        let _ = super::yaml::parse(odd);
    }
}
