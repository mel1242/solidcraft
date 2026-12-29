use super::*;
use crate::scenario::Harness;

/// A package or a project of a block and a post, each a component of the design written.
fn written(h: &Harness, name: &str) -> String {
    let mut s = solidcraft_engine::Session::default();
    s.execute("solid.box", &json!({"length": 10, "width": 20, "height": 30})).unwrap();
    s.execute("solid.cylinder", &json!({"diameter": 4, "height": 50, "x": 40})).unwrap();
    let path = h.dir.join(name).to_string_lossy().into_owned();
    let mut export = json!({"path": path});
    if !name.contains('.') {
        export["format"] = json!("unity-project");
    }
    s.execute("file.export", &export).unwrap();
    path
}

fn harness() -> Harness {
    let mut h = Harness::new();
    h.app.home.open = false;
    h
}

/// Draws until the listing under way is in.
fn listed(h: &mut Harness) {
    for _ in 0..2000 {
        h.frames(1);
        match &h.app.unity_import {
            Some(ask) if ask.contents.is_none() || ask.reading.is_some() => std::thread::sleep(std::time::Duration::from_millis(5)),
            // The window grows to its list.
            _ => return h.frames(4),
        }
    }
    panic!("the file was not listed");
}

fn bodies(h: &Harness) -> usize {
    h.app.session.world_state().unwrap().bodies.len()
}

#[test]
fn models_of_a_project_are_chosen_and_open_each_in_a_tab_or_all_in_one() {
    let mut h = harness();
    let path = written(&h, "Parts");
    crate::file_load::begin(&mut h.app, &path, false);
    listed(&mut h);
    let ask = h.app.unity_import.as_ref().expect("the window is open");
    assert!(ask.chosen.is_empty(), "a project's models are for the person to choose");
    let rows = ask.contents.as_ref().unwrap().assets.clone();
    assert_eq!(rows.iter().map(|r| r.kind.as_str()).collect::<Vec<_>>(), ["prefab", "model"], "prefabs come first");
    let tick = |h: &mut Harness, view: &str, rows: &[usize]| {
        for at in rows {
            h.step(&json!({"click": {"handle": format!("unity_import:{view}:{at}")}})).unwrap();
            h.frames(2);
        }
    };
    tick(&mut h, "files", &[0, 1]);
    assert_eq!(h.app.unity_import.as_ref().map(|a| (a.chosen.len(), a.together)), Some((2, false)));
    let tabs = h.app.docs.count();
    h.step(&json!({"click": {"handle": "dialog:ok"}})).unwrap();
    h.frames(3);
    h.settle();
    assert!(h.app.unity_import.is_none());
    // The first takes the blank design's place.
    assert_eq!((h.app.docs.count(), bodies(&h)), (tabs + 1, 2), "each in a tab of its own");

    // Both in one, an object of the prefab among them.
    crate::file_load::begin(&mut h.app, &path, false);
    listed(&mut h);
    tick(&mut h, "files", &[1]);
    h.step(&json!({"click": {"handle": "unity_import:hierarchy"}})).unwrap();
    listed(&mut h);
    let ask = h.app.unity_import.as_ref().unwrap();
    let objects = ask.contents.as_ref().unwrap().objects.values().next().expect("the hierarchy is listed").clone();
    let object = objects.iter().rposition(|o| o.shape).unwrap();
    tick(&mut h, "objects", &[object]);
    let ask = h.app.unity_import.as_mut().unwrap();
    assert_eq!(ask.chosen.len(), 2);
    ask.together = true;
    let tabs = h.app.docs.count();
    h.frames(2);
    h.step(&json!({"click": {"handle": "dialog:ok"}})).unwrap();
    h.frames(3);
    h.settle();
    assert_eq!((h.app.docs.count(), bodies(&h)), (tabs + 1, 3), "both in one tab");
}

#[test]
fn a_package_starts_with_its_prefabs_ticked_and_joins_the_open_design() {
    let mut h = harness();
    let path = written(&h, "Parts.unitypackage");
    h.app.run("solid.box", json!({"length": 1, "width": 1, "height": 1})).unwrap();
    h.app.drop_path(&path);
    listed(&mut h);
    let ask = h.app.unity_import.as_ref().expect("the window is open");
    assert!(ask.insert && ask.together && !ask.chosen.is_empty());
    let tabs = h.app.docs.count();
    // Given up: nothing comes in.
    h.step(&json!({"click": {"handle": "dialog:cancel"}})).unwrap();
    h.frames(3);
    h.settle();
    assert_eq!((h.app.docs.count(), bodies(&h)), (tabs, 1));

    h.app.drop_path(&path);
    listed(&mut h);
    h.step(&json!({"click": {"handle": "dialog:ok"}})).unwrap();
    h.frames(3);
    h.settle();
    assert_eq!((h.app.docs.count(), bodies(&h)), (tabs, 3), "into the design that is open");
}

#[test]
fn objects_are_listed_below_the_one_they_hang_from() {
    let object = |name: &str, parent: Option<u64>, mesh: bool| {
        let mut object = json!({"name": name, "mesh": mesh, "active": true});
        if let Some(parent) = parent {
            object["parent"] = json!(parent);
        }
        object
    };
    let rows = hierarchy(
        "A.unity",
        &[object("Room", None, false), object("Lamp", None, false), object("Box", Some(0), true), object("Lid", Some(2), false)],
    );
    let shown: Vec<_> = rows.iter().map(|r| (r.label.trim_start(), r.object, r.shape)).collect();
    assert_eq!(shown, [("Room", Some(0), true), ("Box", Some(2), true), ("Lid", Some(3), false), ("Lamp", Some(1), false)]);
    assert!(rows[2].label.starts_with(&INDENT.repeat(2)));
}

#[test]
fn a_file_that_is_no_unity_file_is_not_asked_about() {
    let mut h = harness();
    assert!(question(&mut h.app, "part.step", false).is_none());
    let broken = h.dir.join("broken.unitypackage");
    std::fs::write(&broken, b"nothing").unwrap();
    crate::file_load::begin(&mut h.app, &broken.to_string_lossy(), false);
    for _ in 0..2000 {
        h.frames(1);
        if h.app.unity_import.as_ref().is_none_or(|a| a.error.is_some()) {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert!(h.app.unity_import.as_ref().is_some_and(|a| a.error.is_some()), "it says why");
}
