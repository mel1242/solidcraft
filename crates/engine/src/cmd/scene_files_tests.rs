use std::path::PathBuf;
use std::sync::Arc;

use solidcraft_derive::json;
use solidcraft_geom::MeshGeom;
use solidcraft_scene_files::{Channel, Map, Material, Mesh, Node, Scene, ShapeKey, Texture, blend, fbx};

use super::*;

/// A folder of a test's own, removed when the test ends.
struct Folder(PathBuf);

impl Folder {
    fn new(name: &str) -> Self {
        let folder = std::env::temp_dir().join(format!("solidcraft-scene-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(&folder).unwrap();
        Self(folder)
    }

    fn file(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// A 10 mm cube 50 to the side whose top a shape key raises by 10, with an image as its colour.
fn cube() -> Scene {
    let points = (0..8u8).map(|i| [0, 1, 2].map(|axis| f64::from(i >> axis & 1) * 10.0)).collect();
    let mesh = Mesh {
        name: "Cube".into(),
        points,
        starts: (0..=6).map(|i| i * 4).collect(),
        corners: [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]].into_iter().flatten().collect(),
        keys: vec![ShapeKey { name: "Tall".into(), offsets: (4..8).map(|p| (p, [0.0, 0.0, 10.0])).collect(), weight: 0.0 }],
        ..Default::default()
    };
    let mut paint = Material::new("Paint");
    paint.maps.insert(Channel::Color, Map::new(0));
    let place = [[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [50.0, 0.0, 0.0, 1.0]];
    Scene {
        name: "Cube".into(),
        nodes: vec![Node { local: place, mesh: Some(0), slots: vec![Some(0)], ..Node::new("Block") }],
        meshes: vec![mesh],
        materials: vec![paint],
        textures: vec![Texture { name: "Dots".into(), file: "dots.png".into(), bytes: Arc::from([0x89, b'P', b'N', b'G']) }],
        ..Default::default()
    }
}

/// The design's bodies: how many, their volume and the box round them.
fn measured(s: &mut Session) -> (usize, f64, [f64; 6]) {
    let world = s.world_state().unwrap();
    let mut size = [f64::MAX, f64::MAX, f64::MAX, f64::MIN, f64::MIN, f64::MIN];
    let mut volume = 0.0;
    for body in &world.bodies {
        let mesh = body.body.mesh(&solidcraft_kernel::MeshTolerance::chord(0.01)).unwrap();
        volume += mesh.measure().volume;
        for p in &mesh.positions {
            for (k, v) in [p.x, p.y, p.z].into_iter().enumerate() {
                size[k] = size[k].min(v);
                size[k + 3] = size[k + 3].max(v);
            }
        }
    }
    (world.bodies.len(), volume, size)
}

fn close(a: f64, b: f64) -> bool {
    (a - b).abs() <= 1e-3 * b.abs().max(1.0)
}

fn opened(path: &str) -> Session {
    let mut s = Session::default();
    s.execute("doc.open", &json!({"path": path})).unwrap();
    s
}

/// The way to a printer: each kind of file opens as mesh bodies, which are written as STL and 3MF.
#[test]
fn fbx_blender_and_unity_files_open_and_are_written_for_printing() {
    let dir = Folder::new("print");
    for extension in ["fbx", "blend", "unitypackage"] {
        let source = dir.file(&format!("cube.{extension}"));
        let format = SceneFormat::of(&source).unwrap();
        let (files, _) = scenes::write(&cube(), format, "cube", &WriteOptions::default()).unwrap();
        std::fs::write(&source, &files[0].1).unwrap();
        let mut s = opened(&source);
        let (bodies, volume, size) = measured(&mut s);
        assert_eq!(bodies, 1, "{extension}");
        assert!(close(volume, 1000.0), "{extension}: {volume}");
        assert!(size.iter().zip([50.0, 0.0, 0.0, 60.0, 10.0, 10.0]).all(|(a, b)| close(*a, b)), "{extension}: {size:?}");
        for print in ["stl", "3mf"] {
            let printed = dir.file(&format!("{extension}.{print}"));
            s.execute("file.export", &json!({"path": printed})).unwrap();
            let (_, volume, _) = measured(&mut opened(&printed));
            assert!(close(volume, 1000.0), "{extension} as {print}: {volume}");
        }
        // Inserted in a design, it is a component of its own.
        let mut design = Session::default();
        design.execute("solid.box", &json!({"width": 5, "length": 5, "height": 5})).unwrap();
        design.execute("file.insert_mesh", &json!({"path": source})).unwrap();
        assert_eq!(measured(&mut design).0, 2, "{extension}");
    }
}

/// A design leaves as each kind of file at its size and place, with its look.
#[test]
fn a_design_is_written_as_fbx_blender_and_unity_files() {
    let dir = Folder::new("export");
    let mut s = Session::default();
    s.execute("solid.box", &json!({"width": 20, "length": 10, "height": 5, "name": "Plate"})).unwrap();
    s.execute("solid.cylinder", &json!({"base": [40, 0, 0], "radius": 5, "height": 30, "operation": "new", "name": "Pin"})).unwrap();
    let (bodies, volume, size) = measured(&mut s);
    for (name, extra) in [
        ("d.fbx", json!({})),
        ("d.blend", json!({})),
        ("d.unitypackage", json!({"unity_pipeline": "universal"})),
        ("d.zip", json!({"format": "unity-project", "unity_version": "6000.0"})),
        ("project", json!({"format": "unity-project"})),
    ] {
        let path = dir.file(name);
        let mut params = extra;
        params["path"] = json!(path);
        let reply = s.execute("file.export", &params).unwrap();
        assert!(reply["bytes"].as_u64().unwrap() > 0, "{name}");
        // A project is not opened as a file: converting reads both its forms.
        let design = if params.get("format").is_some() {
            let blend = dir.file(&format!("{name}.back.blend"));
            s.execute("file.convert", &json!({"input": path, "output": blend})).unwrap();
            blend
        } else {
            path
        };
        let back = measured(&mut opened(&design));
        assert_eq!(back.0, bodies, "{name}");
        assert!(close(back.1, volume), "{name}: {} is not {volume}", back.1);
        assert!(back.2.iter().zip(size).all(|(a, b)| close(*a, b)), "{name}: {:?} is not {size:?}", back.2);
    }
    let version = std::fs::read_to_string(dir.0.join("project/ProjectSettings/ProjectVersion.txt")).unwrap();
    assert!(version.starts_with("m_EditorVersion: 2022.3.22f1"), "{version}");
    // The prefab in the project opens where it is.
    let prefab = walk(&dir.0.join("project/Assets")).into_iter().find(|p| p.extension().is_some_and(|e| e == "prefab")).unwrap();
    assert_eq!(measured(&mut opened(&prefab.to_string_lossy())).0, bodies);
    for (bad, said) in [(json!({"unity_version": "2019.4"}), "2022.3 or 6000.0"), (json!({"hierarchy": 1}), "hierarchy")] {
        let mut params = bad;
        params["path"] = json!(dir.file("bad"));
        params["format"] = json!("unity-project");
        let error = s.execute("file.export", &params).unwrap_err().to_string();
        assert!(error.contains(said), "{error}");
    }
}

/// A custom FBX holds what the design shows beside its bodies, and says what it can't hold.
#[test]
fn a_custom_fbx_has_the_folders_hidden_bodies_sketches_and_pictures() {
    let dir = Folder::new("custom");
    let mut s = Session::default();
    s.execute("solid.box", &json!({"width": 20, "length": 10, "height": 5, "name": "Plate"})).unwrap();
    s.execute("solid.cylinder", &json!({"base": [40, 0, 0], "radius": 5, "height": 30, "operation": "new", "name": "Pin"})).unwrap();
    let names: Vec<String> = s.world_state().unwrap().bodies.iter().map(|b| b.name.clone()).collect();
    let [plate, pin] = names.as_slice() else { panic!("{names:?}") };
    s.execute("browser.group", &json!({"folder": "bodies", "name": "Fasteners", "items": [pin]})).unwrap();
    s.execute("browser.visibility", &json!({"visible": false, "items": [pin]})).unwrap();
    let image = dir.file("dot.png");
    std::fs::write(&image, crate::drawing_pictures::tests::png(4, 2)).unwrap();
    s.execute("canvas.decal", &json!({"path": image, "face": [5, 10, 5], "width": 4, "name": "Label"})).unwrap();
    s.execute("sketch.create", &json!({"plane": "XY", "name": "Path"})).unwrap();
    s.execute("sketch.line", &json!({"points": [[0, 50], [30, 50]]})).unwrap();
    s.execute("sketch.finish", &json!({})).unwrap();

    let path = dir.file("d.fbx");
    let export = |s: &mut Session, extra: Value| {
        let mut params = extra;
        params["path"] = json!(path);
        s.execute("file.export", &params)
    };
    for program in ["blender", "unity"] {
        let plain = export(&mut s, json!({"fbx_preset": program})).unwrap();
        assert!(plain.get("warnings").is_none(), "{plain}");
        let read = |path: &str| fbx::read(&std::fs::read(path).unwrap(), fbx::Axes::File, &mut |name| Err(name.to_string())).unwrap();
        let shapes = |scene: &Scene| scene.nodes.iter().filter(|n| n.mesh.is_some()).map(|n| (n.name.clone(), n.visible)).collect::<Vec<_>>();
        assert_eq!(shapes(&read(&path)), [(plate.clone(), true), (pin.clone(), true)]);

        let reply = export(&mut s, json!({"fbx_preset": program, "fbx_custom": true})).unwrap();
        let scene = read(&path);
        let sheets = shapes(&scene);
        for wanted in [(plate.as_str(), true), (pin, false), ("Path", true), ("Label", true)] {
            assert!(sheets.iter().any(|(name, shown)| (name.as_str(), *shown) == wanted), "{program}: {wanted:?} is not in {sheets:?}");
        }
        assert_eq!(sheets.len(), 4);
        let parent = scene.nodes.iter().find(|n| n.name == *pin).and_then(|n| n.parent).unwrap();
        assert_eq!(scene.nodes[parent].name, "Fasteners");
        let label = scene.nodes.iter().find(|n| n.name == "Label").and_then(|n| n.mesh).unwrap();
        assert_eq!(scene.meshes[label].uvs.len(), 1);
        assert_eq!(scene.textures.len(), 1, "the picture is in the file");
        let warnings = reply["warnings"].to_string();
        assert!(warnings.contains("Path") && warnings.contains("tubes"), "{warnings}");
        // Chosen bodies come alone.
        export(&mut s, json!({"fbx_preset": program, "fbx_custom": true, "bodies": [plate]})).unwrap();
        assert_eq!(shapes(&read(&path)).len(), 1);
    }
    for (bad, said) in [
        (json!({"fbx_custom": true}), "fbx_preset"),
        (json!({"fbx_preset": "maya"}), "blender or unity"),
        (json!({"fbx_preset": "unity", "fbx_custom": "yes"}), "true or false"),
    ] {
        let error = export(&mut s, bad).unwrap_err().to_string();
        assert!(error.contains(said), "{error}");
    }
}

fn walk(folder: &std::path::Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for entry in std::fs::read_dir(folder).unwrap().flatten() {
        let path = entry.path();
        if path.is_dir() { files.extend(walk(&path)) } else { files.push(path) }
    }
    files
}

/// From one program's file to another's the shape keys, images and materials go along, and the open
/// design is left alone.
#[test]
fn a_conversion_keeps_shape_keys_images_and_materials() {
    let dir = Folder::new("convert");
    let source = dir.file("cube.fbx");
    std::fs::write(&source, fbx::write(&cube(), &fbx::Options::default()).unwrap().0).unwrap();
    let mut s = Session::default();
    s.execute("solid.box", &json!({"width": 5, "length": 5, "height": 5})).unwrap();
    let (revision, before) = (s.revision, measured(&mut s));
    let mut from = source.clone();
    for output in ["a.blend", "b.unitypackage", "project", "c.zip", "g.glb", "d.fbx"] {
        let to = dir.file(output);
        let mut params = json!({"input": from, "output": to});
        if matches!(output, "project" | "c.zip") {
            params["format"] = json!("unity-project");
        }
        let reply = s.execute("file.convert", &params).unwrap();
        let held = ["meshes", "shape_keys", "materials", "textures"].map(|k| reply[k].as_u64().unwrap());
        assert_eq!(held, [1, 1, 1, 1], "{from}: {reply}");
        assert_eq!(reply["warnings"], json!([]), "{output}");
        from = to;
    }
    let last = fbx::read(&std::fs::read(&from).unwrap(), fbx::Axes::File, &mut |n| Err(n.into())).unwrap();
    assert_eq!((last.meshes[0].keys[0].name.as_str(), &*last.textures[0].bytes), ("Tall", &[0x89, b'P', b'N', b'G'][..]));
    // GLB and OBJ: the library and the image go beside an OBJ.
    s.execute("file.convert", &json!({"input": source, "output": dir.file("e.glb")})).unwrap();
    let reply = s.execute("file.convert", &json!({"input": source, "output": dir.file("f.obj")})).unwrap();
    let files: Vec<_> = reply["files"].as_array().unwrap().iter().filter_map(Value::as_str).collect();
    assert!(files.len() == 3 && files[0].ends_with("f.obj") && files.iter().all(|f| std::path::Path::new(f).is_file()), "{files:?}");
    assert_eq!((s.revision, measured(&mut s)), (revision, before), "the open design is as it was");
}

/// To a format for printing, the meshes are written as the shape keys asked for give them; from a
/// file that is no scene, such as STEP or STL, the bodies are.
#[test]
fn a_conversion_reaches_the_formats_a_printer_takes_and_starts_from_any_file() {
    let dir = Folder::new("printing");
    let source = dir.file("cube.blend");
    std::fs::write(&source, blend::write(&cube()).unwrap().0).unwrap();
    let mut s = Session::default();
    for (weight, volume) in [(0.0, 1000.0), (0.5, 1500.0), (1.0, 2000.0)] {
        for output in ["cube.stl", "cube.3mf"] {
            let to = dir.file(output);
            let params = json!({"input": source, "output": to, "shape_keys": {"Tall": weight}, "overwrite": true});
            s.execute("file.convert", &params).unwrap();
            let (_, built, _) = measured(&mut opened(&to));
            assert!(close(built, volume), "{output} at {weight}: {built}");
        }
    }
    for output in ["back.fbx", "back.unitypackage", "back.3mf"] {
        let to = dir.file(output);
        let reply = s.execute("file.convert", &json!({"input": dir.file("cube.stl"), "output": to})).unwrap();
        // The component the file is, and the body in it.
        assert_eq!((&reply["meshes"], &reply["objects"]), (&json!(1), &json!(2)), "{output}: {reply}");
        assert_eq!(reply["bytes"].as_u64().unwrap(), std::fs::metadata(&to).unwrap().len());
        assert!(close(measured(&mut opened(&to)).1, 2000.0), "{output}");
    }
    // The shape keys of a GLB are set as any other file's.
    let glb = dir.file("cube.glb");
    s.execute("file.convert", &json!({"input": source, "output": glb})).unwrap();
    let params = json!({"input": glb, "output": dir.file("tall.stl"), "shape_keys": {"Tall": 1}});
    assert_eq!(s.execute("file.convert", &params).unwrap()["shape_keys"], json!(1));
    assert!(close(measured(&mut opened(&dir.file("tall.stl"))).1, 2000.0));
}

/// A robot's meshes go beside its file: none of them replaces one that is there unless asked to,
/// and the reply names and counts them all.
#[test]
fn a_conversion_to_several_files_replaces_none_unasked() {
    let dir = Folder::new("several");
    let source = dir.file("cube.fbx");
    std::fs::write(&source, fbx::write(&cube(), &fbx::Options::default()).unwrap().0).unwrap();
    let mut s = Session::default();
    for (folder, output, format) in [("urdf", "robot.urdf", "urdf"), ("mjcf", "robot.xml", "mjcf"), ("sdf", "robot", "sdf")] {
        std::fs::create_dir_all(dir.0.join(folder)).unwrap();
        let to = dir.file(&format!("{folder}/{output}"));
        let mut params = json!({"input": source, "output": to, "format": format});
        let reply = s.execute("file.convert", &params).unwrap();
        let files: Vec<PathBuf> = reply["files"].as_array().unwrap().iter().filter_map(Value::as_str).map(PathBuf::from).collect();
        let on_disk = walk(&dir.0.join(folder));
        assert!(files.len() > 1 && files.len() == on_disk.len() && files.iter().all(|f| on_disk.contains(f)), "{format}: {files:?}");
        assert!(format == "sdf" || files[0] == Path::new(&to), "{format}: {files:?}");
        let bytes: u64 = files.iter().map(|f| std::fs::metadata(f).unwrap().len()).sum();
        assert_eq!(reply["bytes"], json!(bytes), "{format}");
        // Only a mesh is left, and it is someone's.
        let mesh = files.iter().find(|f| f.extension().is_some_and(|e| e == "stl")).unwrap();
        files.iter().filter(|f| *f != mesh).for_each(|f| std::fs::remove_file(f).unwrap());
        std::fs::write(mesh, b"mine").unwrap();
        let error = s.execute("file.convert", &params).unwrap_err().to_string();
        assert!(error.contains("already there") && error.contains(&*mesh.to_string_lossy()), "{format}: {error}");
        assert_eq!((walk(&dir.0.join(folder)), std::fs::read(mesh).unwrap()), (vec![mesh.clone()], b"mine".to_vec()));
        params["overwrite"] = json!(true);
        s.execute("file.convert", &params).unwrap();
        assert_ne!(std::fs::read(mesh).unwrap(), b"mine");
    }
}

#[test]
fn a_conversion_refuses_what_it_cannot_do_and_writes_nothing() {
    let dir = Folder::new("refused");
    let source = dir.file("cube.fbx");
    std::fs::write(&source, fbx::write(&cube(), &fbx::Options::default()).unwrap().0).unwrap();
    std::fs::write(dir.file("taken.blend"), b"mine").unwrap();
    std::fs::write(dir.file("taken.stl"), b"mine").unwrap();
    let mut s = Session::default();
    let mut refused = |params: Value| s.execute("file.convert", &params).unwrap_err().to_string();
    for (params, said) in [
        (json!({"output": dir.file("a.blend")}), "input"),
        (json!({"input": source}), "output"),
        (json!({"input": source, "output": dir.file("a.xyz")}), "a.xyz"),
        (json!({"input": source, "output": dir.file("taken.blend")}), "already there"),
        (json!({"input": source, "output": dir.file("taken.stl")}), "already there"),
        (json!({"input": source, "output": dir.file("a.blend"), "shape_keys": {"Wide": 1}}), "it has Tall"),
        (json!({"input": source, "output": dir.file("a.blend"), "asset": "Cube"}), "asset"),
        (json!({"input": dir.file("taken.stl"), "output": dir.file("a.blend"), "shape_keys": {"Tall": 1}}), "shape_keys"),
        (json!({"input": dir.file("missing.fbx"), "output": dir.file("a.blend")}), "missing.fbx"),
        (json!({"input": dir.file("taken.blend"), "output": dir.file("a.fbx")}), "taken.blend"),
    ] {
        let error = refused(params.clone());
        assert!(error.contains(said), "{params}: {error}");
    }
    assert!(!dir.0.join("a.blend").exists() && !dir.0.join("a.fbx").exists());
    assert_eq!(std::fs::read(dir.file("taken.blend")).unwrap(), b"mine");
}
