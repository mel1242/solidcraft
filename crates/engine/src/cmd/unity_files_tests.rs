use solidcraft_derive::json;

use super::*;

/// A design of a block and a post in a component each, written as a Unity package or project.
fn written(folder: &std::path::Path, name: &str) -> String {
    let mut s = Session::default();
    s.execute("solid.box", &json!({"length": 10, "width": 20, "height": 30})).unwrap();
    s.execute("solid.cylinder", &json!({"diameter": 4, "height": 50, "x": 40})).unwrap();
    let path = folder.join(name).to_string_lossy().into_owned();
    let mut export = json!({"path": path});
    if !name.contains('.') {
        export["format"] = json!("unity-project");
    }
    s.execute("file.export", &export).unwrap();
    path
}

fn folder(name: &str) -> std::path::PathBuf {
    let folder = std::env::temp_dir().join(format!("solidcraft-unity-files-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&folder);
    std::fs::create_dir_all(&folder).unwrap();
    folder
}

#[test]
fn unity_models_are_listed_and_the_chosen_ones_come_in() {
    let folder = folder("chosen");
    for name in ["Parts.unitypackage", "Parts"] {
        let path = written(&folder, name);
        let mut s = Session::default();
        let listed = s.execute("file.unity_contents", &json!({"path": path})).unwrap();
        assert_eq!(listed["name"], json!("Parts"));
        let assets: Vec<_> = listed["assets"].as_array().unwrap().iter().map(|a| (a["kind"].as_str().unwrap(), a["used"] == json!(true))).collect();
        assert_eq!(assets, [("prefab", false), ("model", true)], "the prefab shows the model");
        let (prefab, model) = (listed["assets"][0]["path"].clone(), listed["assets"][1]["path"].clone());

        let hierarchy = s.execute("file.unity_contents", &json!({"path": path, "asset": prefab})).unwrap();
        let objects = hierarchy["objects"].as_array().unwrap();
        let shape = objects.iter().position(|o| o["mesh"] == json!(true)).unwrap();

        // Into the open design: a component for each model.
        s.execute("solid.box", &json!({"length": 1, "width": 1, "height": 1})).unwrap();
        let models = json!([{"asset": prefab}, {"asset": model}, {"asset": prefab, "object": shape}]);
        let made = s.execute("file.insert_unity", &json!({"path": path, "models": models})).unwrap();
        let counts: Vec<usize> = made["models"].as_array().unwrap().iter().map(|m| m["bodies"].as_array().unwrap().len()).collect();
        assert_eq!(counts, [2, 2, 1], "{made}");
        assert_eq!(s.world_state().unwrap().bodies.len(), 6);
        s.execute("edit.undo", &json!({})).unwrap();
        assert_eq!(s.world_state().unwrap().bodies.len(), 1, "they came in as one step");

        // As a design of their own, named after the one model.
        let opened = s.execute("doc.open", &json!({"path": path, "models": [{"asset": "Parts.fbx"}]})).unwrap();
        assert_eq!((opened["bodies"].as_array().unwrap().len(), s.doc.features.len()), (2, 1));
        assert_eq!(s.doc.name, "Parts");
        s.execute("doc.open", &json!({"path": path})).unwrap();
        assert_eq!((s.doc.name.as_str(), s.world_state().unwrap().bodies.len()), ("Parts", 2));
    }
    let _ = std::fs::remove_dir_all(folder);
}

#[test]
fn a_wrong_choice_of_unity_models_changes_nothing() {
    let folder = folder("wrong");
    let path = written(&folder, "Parts.unitypackage");
    let mut s = Session::default();
    s.execute("solid.box", &json!({"length": 1, "width": 1, "height": 1})).unwrap();
    for (models, says) in [
        (json!([]), "1 to 200"),
        (json!([{"asset": "Missing.prefab"}]), "Missing.prefab"),
        (json!([{"asset": "Parts.prefab", "object": 999}]), "999"),
        (json!([{"asset": "Parts.prefab"}, {"asset": "Missing.prefab"}]), "Missing.prefab"),
        (json!("Parts.prefab"), "models"),
    ] {
        for command in ["file.insert_unity", "doc.open"] {
            let e = s.execute(command, &json!({"path": path, "models": models})).unwrap_err().to_string();
            assert!(e.contains(says), "{command}: {e}");
        }
        assert_eq!(s.world_state().unwrap().bodies.len(), 1);
    }
    let step = folder.join("part.step").to_string_lossy().into_owned();
    s.execute("file.export", &json!({"path": step})).unwrap();
    assert!(s.execute("file.unity_contents", &json!({"path": step})).is_err());
    assert!(s.execute("doc.open", &json!({"path": step, "models": [{"asset": "a"}]})).is_err());
    let _ = std::fs::remove_dir_all(folder);
}
