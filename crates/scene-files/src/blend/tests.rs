use super::*;
use crate::tests::{Loss, hostile, nothing, same, sample};
use crate::*;

fn back(bytes: &[u8]) -> Result<Scene> {
    read(bytes, &mut nothing)
}

#[test]
fn a_scene_comes_back_from_a_blender_file() {
    let scene = sample();
    let (bytes, notes) = write(&scene).unwrap();
    assert!(notes.is_empty(), "{notes:?}");
    let read = back(&bytes).unwrap();
    same(&read, &scene, Loss::default());
    assert!(read.notes.is_empty(), "{:?}", read.notes);
    assert_eq!(read.name, "Sample");
    assert_eq!(write(&scene).unwrap().0, bytes, "the same scene gives the same file");
}

#[test]
fn a_packed_file_reads_the_same() {
    use std::io::Write;
    let (bytes, _) = write(&sample()).unwrap();
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gzip.write_all(&bytes).unwrap();
    same(&back(&gzip.finish().unwrap()).unwrap(), &sample(), Loss::default());
}

/// Every offset the file's own layouts name lies in its structures, and pointers and lists agree:
/// what a program that opens it counts on.
#[test]
fn the_layouts_written_hold_what_the_blocks_do() {
    let (bytes, _) = write(&sample()).unwrap();
    let file = dna::File::read(&bytes).unwrap();
    for block in &file.blocks {
        let Some(layout) = file.structs.get(block.sdna).filter(|_| !matches!(block.code.as_str(), "DNA1" | "ENDB")) else { continue };
        // Raw data names the first layout, as in Blender's own files.
        if layout.name != "Link" {
            assert_eq!(block.bytes.len(), layout.size * block.count, "{}", layout.name);
        }
        assert_eq!(block.bytes.len() % 4, 0, "{}", layout.name);
        assert_eq!(layout.size % 4, 0, "{}", layout.name);
    }
}

/// Collections in collections, an object in two of them, and one hidden.
#[test]
fn collections_keep_their_nesting_and_members() {
    let mut scene = sample();
    scene.layers.push(Layer { name: "Inner".into(), parent: Some(1), visible: false });
    scene.nodes[1].layers = vec![0, 2];
    scene.nodes[2].layers = Vec::new();
    let read = back(&write(&scene).unwrap().0).unwrap();
    let layers: Vec<_> = read.layers.iter().map(|l| (l.name.as_str(), l.parent, l.visible)).collect();
    assert_eq!(layers, [("Body", None, true), ("Detail", None, true), ("Inner", Some(1), false)]);
    let of = |name: &str| read.nodes.iter().find(|n| n.name == name).unwrap().layers.clone();
    assert_eq!((of("Top"), of("Holder")), (vec![0, 2], vec![]));
}

/// A second object that shows the first one's mesh in another material.
#[test]
fn an_object_keeps_its_own_materials_on_a_shared_mesh() {
    let mut scene = sample();
    scene.nodes[3].slots = vec![Some(1)];
    let read = back(&write(&scene).unwrap().0).unwrap();
    assert_eq!(
        read.nodes.iter().filter(|n| n.mesh.is_some()).map(|n| n.slots.clone()).collect::<Vec<_>>(),
        [vec![Some(0), Some(1)], vec![Some(2)], vec![Some(1)]]
    );
    assert_eq!(read.nodes[1].mesh, read.nodes[3].mesh);
}

/// One image that holds roughness in green and metal in blue, and smoothness turned over.
#[test]
fn parts_of_an_image_and_their_inverse_come_back() {
    let mut scene = sample();
    let part = |pick, invert| Map { pick, invert, ..Map::new(1) };
    scene.materials[1].maps.insert(Channel::Metallic, part(Pick::Blue, false));
    scene.materials[1].maps.insert(Channel::Roughness, part(Pick::Green, true));
    scene.materials[2].maps.insert(Channel::Opacity, part(Pick::Alpha, false));
    let read = back(&write(&scene).unwrap().0).unwrap();
    let of = |m: usize, c| read.materials[m].maps.get(&c).map(|t| (t.pick, t.invert));
    assert_eq!(of(1, Channel::Metallic), Some((Pick::Blue, false)));
    assert_eq!(of(1, Channel::Roughness), Some((Pick::Green, true)));
    assert_eq!(of(2, Channel::Opacity), Some((Pick::Alpha, false)));
}

/// Which mix of an image and its inverse a file says, by the number of its Invert node.
#[test]
fn an_image_is_inverted_as_far_as_its_node_says() {
    let mut scene = sample();
    scene.materials[1].maps.insert(Channel::Roughness, Map { invert: true, ..Map::new(1) });
    let (bytes, _) = write(&scene).unwrap();
    // The factor is the only socket whose number is 1 and whose range ends there, after its name.
    let file = dna::File::read(&bytes).unwrap();
    let sockets: Vec<usize> = file
        .blocks
        .iter()
        .filter(|b| b.code == "DATA" && file.structs[b.sdna].name == "bNodeSocketValueFloat")
        .map(|b| b.bytes.as_ptr() as usize - bytes.as_ptr() as usize)
        .collect();
    let value = file.structure("bNodeSocketValueFloat").unwrap().fields["value"].offset;
    let inverted = |share: f32| {
        let mut results = Vec::new();
        for at in &sockets {
            let mut bytes = bytes.clone();
            bytes[at + value..at + value + 4].copy_from_slice(&share.to_le_bytes());
            let read = back(&bytes).unwrap();
            let map = &read.materials[1].maps[&Channel::Roughness];
            results.push((map.invert, read.notes.iter().any(|n| n.contains("inverted in part"))));
        }
        results
    };
    assert_eq!(inverted(0.0).iter().filter(|r| **r == (false, false)).count(), 1, "one socket is the factor");
    assert_eq!(inverted(0.75).iter().filter(|r| **r == (true, true)).count(), 1);
    assert_eq!(inverted(0.25).iter().filter(|r| **r == (false, true)).count(), 1);
    assert!(inverted(1.0).iter().all(|r| *r == (true, false)));
}

/// Before 3.6 each face says where its corners are.
#[test]
fn faces_keep_to_their_own_corners() {
    let (starts, corners, faces) = read::kept_faces_of(&[(0, 3), (3, 2), (5, 4)], 9).unwrap();
    assert_eq!((starts, corners, faces), (vec![0, 3, 7], vec![0, 1, 2, 5, 6, 7, 8], vec![0, 2]));
    assert!(read::kept_faces_of(&[(0, 4), (6, 4)], 9).is_err(), "past the end");
    assert!(read::kept_faces_of(&[(0, usize::MAX), (1, usize::MAX)], 9).is_err());
    let shared = read::kept_faces_of(&vec![(0, 1000); 1_000_000], 1000);
    assert!(shared.unwrap_err().to_string().contains("share their corners"));
}

#[test]
fn hostile_blender_files_never_panic() {
    hostile(&write(&sample()).unwrap().0, back);
    assert!(back(b"BLENDER-v405").is_err());
    assert!(back(b"PK\x03\x04").unwrap_err().to_string().contains("not a Blender file"));
}

/// A box shaded flat by its normals, though its faces are smooth, as a CAD body's mesh is: its
/// edges are sharp in Blender, so it is not shown rounded. A cylinder's side stays smooth.
#[test]
fn normals_that_part_at_an_edge_come_back_from_a_sharp_edge() {
    let points: Vec<[f64; 3]> = (0..8u8).map(|i| [0, 1, 2].map(|axis| f64::from(i >> axis & 1))).collect();
    let faces = [[0u32, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]];
    let mut mesh = Mesh {
        name: "Box".into(),
        points,
        starts: (0..=6).map(|i| i * 4).collect(),
        corners: faces.into_iter().flatten().collect(),
        smooth: vec![true; 6],
        ..Default::default()
    };
    let rounded = mesh.shown_normals();
    mesh.smooth.clear();
    let flat = mesh.shown_normals();
    mesh.smooth = vec![true; 6];
    for normals in [rounded, flat] {
        mesh.normals = normals.clone();
        let scene = Scene { nodes: vec![Node { mesh: Some(0), ..Node::new("Box") }], meshes: vec![mesh.clone()], ..Default::default() };
        let read = back(&write(&scene).unwrap().0).unwrap();
        let got = read.meshes[0].shown_normals();
        assert!(got.iter().zip(&normals).all(|(a, b)| a.iter().zip(b).all(|(a, b)| (a - b).abs() < 1e-6)), "{got:?}");
        assert_eq!(read.meshes[0].smooth, [true; 6]);
    }
}
