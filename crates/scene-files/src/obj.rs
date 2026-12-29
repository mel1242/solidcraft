//! A [`Scene`] as an OBJ file with its material library and images, in millimetres with Z up as
//! SolidCraft's own OBJ export is. The format has no objects in objects and no shape keys: every
//! mesh is written where it is seen, with its shape keys at their weights.

use std::fmt::Write as _;

use crate::glb::shown_color;
use crate::scene::Names;
use crate::{Channel, Error, Material, Result, Scene};

/// A file by its name, to write beside the others.
pub type NamedFile = (String, Vec<u8>);

/// Writes the scene's visible objects as `<stem>.obj`, `<stem>.mtl` and the images, the OBJ first.
///
/// # Errors
/// The scene is not whole ([`Scene::check`]) or shows no mesh.
pub fn write(scene: &Scene, stem: &str) -> Result<(Vec<NamedFile>, Vec<String>)> {
    scene.check()?;
    let mut notes = Vec::new();
    let library = format!("{stem}.mtl");
    let mut obj = String::from("# SolidCraft\n");
    let has_materials = !scene.materials.is_empty();
    if has_materials {
        let _ = writeln!(obj, "mtllib {library}");
    }
    // A name ends at a space in this format.
    let word = |name: &str| name.split_whitespace().collect::<Vec<_>>().join("_");
    let mut names = Names::default();
    let mut materials: Vec<(String, &Material)> = scene.materials.iter().map(|m| (names.unique(&word(&m.name), "Material"), m)).collect();
    // A face with no material would get the one before it.
    let default = Material::new("Default");
    let default_name = names.unique(&default.name, "Default");
    let mut plain = false;
    let mut names = Names::default();
    let (mut points, mut coords, mut normals) = (0usize, 0usize, 0usize);
    let mut written = 0;
    for ((node, world), shown) in scene.nodes.iter().zip(scene.worlds()).zip(scene.shown()) {
        let Some(mesh) = node.mesh.and_then(|m| scene.meshes.get(m)).filter(|_| shown) else { continue };
        let mut mesh = mesh.clone();
        mesh.points = mesh.posed(|k| k.weight);
        let mesh = mesh.placed(&world);
        let _ = writeln!(obj, "o {}", names.unique(&word(&node.name), "Object"));
        for [x, y, z] in &mesh.points {
            let _ = writeln!(obj, "v {} {} {}", *x as f32, *y as f32, *z as f32);
        }
        let uv = mesh.uvs.first();
        for [u, v] in uv.iter().flat_map(|l| &l.coords) {
            let _ = writeln!(obj, "vt {} {}", *u as f32, *v as f32);
        }
        let shading = mesh.shown_normals();
        for [x, y, z] in &shading {
            let _ = writeln!(obj, "vn {} {} {}", *x as f32, *y as f32, *z as f32);
        }
        let mut current = None;
        for (f, face) in mesh.faces().enumerate() {
            let slot = mesh.slot(f);
            if current != Some(slot) {
                current = Some(slot);
                let own = node.slots.get(slot as usize).copied().flatten().and_then(|m| materials.get(m));
                plain |= has_materials && own.is_none();
                if has_materials {
                    let _ = writeln!(obj, "usemtl {}", own.map_or(&default_name, |(name, _)| name));
                }
            }
            obj.push('f');
            for corner in face {
                let point = points + mesh.corners.get(corner).map_or(0, |p| *p as usize) + 1;
                let _ = match uv {
                    Some(_) => write!(obj, " {point}/{}/{}", coords + corner + 1, normals + corner + 1),
                    None => write!(obj, " {point}//{}", normals + corner + 1),
                };
            }
            obj.push('\n');
        }
        points += mesh.points.len();
        coords += uv.map_or(0, |l| l.coords.len());
        normals += shading.len();
        written += 1;
    }
    if written == 0 {
        return Err(Error::Invalid("there is no visible mesh to write".into()));
    }
    if affected(scene) {
        notes.push("shape keys are written at the weights the file shows them at: OBJ holds one shape".into());
    }
    let mut out = vec![(format!("{stem}.obj"), obj.into_bytes())];
    if has_materials {
        if plain {
            materials.push((default_name, &default));
        }
        let mut images = Names::default();
        for own in [".obj", ".mtl"] {
            images.with_end(stem, own);
        }
        let files: Vec<Option<String>> = scene.textures.iter().map(|t| (!t.bytes.is_empty()).then(|| images.image(&word(&t.file)))).collect();
        out.push((library, materials_of(&materials, &files).into_bytes()));
        out.extend(scene.textures.iter().zip(files).filter_map(|(t, file)| Some((file?, t.bytes.to_vec()))));
    }
    Ok((out, notes))
}

/// Whether a shape key changes what is written.
fn affected(scene: &Scene) -> bool {
    scene.meshes.iter().any(|m| !m.keys.is_empty())
}

fn materials_of(materials: &[(String, &Material)], files: &[Option<String>]) -> String {
    let mut out = String::from("# SolidCraft\n");
    for (name, m) in materials {
        let line = |out: &mut String, key: &str, [r, g, b]: [f64; 3]| {
            let _ = writeln!(out, "{key} {r:.6} {g:.6} {b:.6}");
        };
        let _ = writeln!(out, "newmtl {name}");
        line(&mut out, "Kd", shown_color(m.color));
        line(&mut out, "Ks", [0.5; 3]);
        line(&mut out, "Ke", m.emission);
        let _ = writeln!(out, "Ns {:.3}\nNi {:.4}\nd {:.4}", (1.0 - m.roughness) * (1.0 - m.roughness) * 1000.0, m.ior, m.faded());
        // The PBR numbers many programs add.
        let _ = writeln!(out, "Pr {:.4}\nPm {:.4}\nillum 2", m.roughness, m.metallic);
        for (channel, map) in &m.maps {
            let key = match channel {
                Channel::Color => "map_Kd",
                Channel::Opacity => "map_d",
                Channel::Metallic => "map_Pm",
                Channel::Roughness => "map_Pr",
                Channel::Normal => "norm",
                Channel::Emission => "map_Ke",
                Channel::Occlusion => continue,
            };
            let Some(file) = files.get(map.texture).and_then(Option::as_ref) else { continue };
            let placed = if map.is_plain() {
                String::new()
            } else {
                format!("-o {} {} 0 -s {} {} 1 ", map.offset[0], map.offset[1], map.scale[0], map.scale[1])
            };
            let _ = writeln!(out, "{key} {placed}{file}");
        }
        out.push('\n');
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::sample;

    #[test]
    fn visible_objects_are_written_in_the_world_with_their_library() {
        let (files, notes) = write(&sample(), "part").unwrap();
        assert_eq!(files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["part.obj", "part.mtl", "Checker.png", "Bumps.png"]);
        assert_eq!(notes.len(), 1);
        let text = String::from_utf8(files[0].1.clone()).unwrap();
        let count = |start: &str| text.lines().filter(|l| l.starts_with(start)).count();
        // The box and the pyramid; the spare one is hidden.
        assert_eq!((count("o "), count("v "), count("f "), count("vt ")), (2, 14, 12, 24));
        // The box's last corner (100, 200, 300), a quarter of (50, 0, 100) further, half as high
        // again, with its axes passed on (x to y, y to z, z to x), then moved.
        let corner = text.lines().filter(|l| l.starts_with("v ")).nth(7).unwrap();
        let numbers: Vec<f64> = corner.split_whitespace().skip(1).map(|n| n.parse().unwrap()).collect();
        for (a, b) in numbers.iter().zip([1000.0 + 325.0 * 1.5, 2000.0 + 112.5, 3000.0 + 200.0]) {
            assert!((a - b).abs() < 1e-3, "{corner}");
        }
        let library = String::from_utf8(files[1].1.clone()).unwrap();
        assert!(library.contains("map_Kd -o 0.25 0.5 0 -s 2 4 1 Checker.png") && library.contains("d 0.5000"));
    }

    /// Faces of no material after ones that have one, and images called as the model's own files.
    #[test]
    fn a_face_without_a_material_and_an_image_get_names_of_their_own() {
        let mut scene = sample();
        scene.nodes[0].slots = vec![Some(0), None];
        scene.textures[0].file = "part.mtl".into();
        scene.textures[1].file = "Part.OBJ".into();
        let (files, _) = write(&scene, "part").unwrap();
        assert_eq!(files.iter().map(|f| f.0.as_str()).collect::<Vec<_>>(), ["part.obj", "part.mtl", "part.001.mtl", "Part.001.OBJ"]);
        let [text, library] = [0, 1].map(|i| String::from_utf8(files[i].1.clone()).unwrap());
        let used: Vec<&str> = text.lines().filter_map(|l| l.strip_prefix("usemtl ")).collect();
        assert_eq!(used, ["Red", "Default", "Red", "Default", "Red", "Default", "Glow"]);
        assert_eq!(library.matches("newmtl Default").count(), 1);
        assert!(library.contains("map_Kd -o 0.25 0.5 0 -s 2 4 1 part.001.mtl"));
        assert!(!String::from_utf8(write(&sample(), "part").unwrap().0[1].1.clone()).unwrap().contains("Default"));
    }
}
