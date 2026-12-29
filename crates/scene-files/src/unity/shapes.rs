//! Unity's built-in meshes, which scenes name by a fixed id: made here to the sizes its manual
//! gives (Primitive and placeholder objects), as polygons, in its frame.

use cad_geom::polygon_lathe::{half_circle, lathe};

use crate::{Mesh, UvLayer};

/// The GUID of the library they are in.
pub(super) const LIBRARY: &str = "0000000000000000e000000000000000";
const SIDES: u32 = 32;
const RINGS: u32 = 16;

/// The built-in mesh with this id.
pub(super) fn built_in(id: i64) -> Option<Mesh> {
    let mut mesh = match id {
        10202 => cube(),
        10206 => turned("Cylinder", &[(0.0, -1.0), (0.5, -1.0), (0.5, 1.0), (0.0, 1.0)], |i| i == 1),
        10207 => turned("Sphere", &half_circle(0.5, RINGS, 0.0, 0.0), |_| true),
        10208 => turned("Capsule", &half_circle(0.5, RINGS, -0.5, 0.5), |_| true),
        10209 => sheet("Plane", [[-5.0, 0.0, -5.0], [-5.0, 0.0, 5.0], [5.0, 0.0, 5.0], [5.0, 0.0, -5.0]]),
        10210 => sheet("Quad", [[-0.5, -0.5, 0.0], [-0.5, 0.5, 0.0], [0.5, 0.5, 0.0], [0.5, -0.5, 0.0]]),
        _ => return None,
    };
    if mesh.smooth.is_empty() {
        mesh.smooth = vec![false; mesh.face_count()];
    }
    Some(mesh)
}

/// The profile (radius, height), from the bottom up, turned about Y; `smooth` says which of its
/// steps are shaded smoothly.
fn turned(name: &str, profile: &[(f64, f64)], smooth: impl Fn(usize) -> bool) -> Mesh {
    let (points, faces) = lathe(profile, SIDES);
    let mut mesh = Mesh { name: name.into(), points, starts: vec![0], ..Default::default() };
    for (step, corners) in faces {
        mesh.corners.extend(corners);
        mesh.starts.push(mesh.corners.len() as u32);
        mesh.smooth.push(smooth(step));
    }
    mesh
}

fn cube() -> Mesh {
    let mut mesh = Mesh { name: "Cube".into(), starts: vec![0], ..Default::default() };
    for i in 0..8u8 {
        mesh.points.push([0, 1, 2].map(|axis| if i >> axis & 1 == 1 { 0.5 } else { -0.5 }));
    }
    for face in [[0, 4, 6, 2], [1, 3, 7, 5], [0, 1, 5, 4], [2, 6, 7, 3], [0, 2, 3, 1], [4, 5, 7, 6]] {
        mesh.corners.extend(face);
        mesh.starts.push(mesh.corners.len() as u32);
    }
    let coords = [[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]].repeat(6);
    mesh.uvs.push(UvLayer { name: "UVMap".into(), coords });
    mesh
}

fn sheet(name: &str, points: [[f64; 3]; 4]) -> Mesh {
    let coords = vec![[0.0, 0.0], [0.0, 1.0], [1.0, 1.0], [1.0, 0.0]];
    Mesh {
        name: name.into(),
        points: points.to_vec(),
        starts: vec![0, 4],
        corners: vec![0, 1, 2, 3],
        uvs: vec![UvLayer { name: "UVMap".into(), coords }],
        ..Default::default()
    }
}
