//! Unity's built-in meshes, which scenes name by a fixed id: made here to the sizes its manual
//! gives (Primitive and placeholder objects), as polygons, in its frame.

use std::f64::consts::{PI, TAU};

use cad_geom::det::DetMath;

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
        10207 => turned("Sphere", &arc(-1.0, 1.0, 0.0, 0.0), |_| true),
        10208 => turned("Capsule", &arc(-1.0, 1.0, -0.5, 0.5), |_| true),
        10209 => sheet("Plane", [[-5.0, 0.0, -5.0], [-5.0, 0.0, 5.0], [5.0, 0.0, 5.0], [5.0, 0.0, -5.0]]),
        10210 => sheet("Quad", [[-0.5, -0.5, 0.0], [-0.5, 0.5, 0.0], [0.5, 0.5, 0.0], [0.5, -0.5, 0.0]]),
        _ => return None,
    };
    if mesh.smooth.is_empty() {
        mesh.smooth = vec![false; mesh.face_count()];
    }
    Some(mesh)
}

/// A half circle of radius 0.5 from the bottom to the top, its lower and upper quarters about
/// these heights: (radius, height).
fn arc(from: f64, to: f64, low: f64, high: f64) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for ring in 0..=RINGS {
        let t = f64::from(ring) / f64::from(RINGS);
        let (sin, cos) = ((from + (to - from) * t) * PI / 2.0).det_sin_cos();
        let radius = if ring == 0 || ring == RINGS { 0.0 } else { 0.5 * cos };
        if ring == RINGS / 2 && low != high {
            out.push((0.5, low));
        }
        out.push((radius, 0.5 * sin + if ring < RINGS / 2 { low } else { high }));
    }
    out
}

/// The profile (radius, height), from the bottom up, turned about Y.
fn turned(name: &str, profile: &[(f64, f64)], smooth: impl Fn(usize) -> bool) -> Mesh {
    let mut mesh = Mesh { name: name.into(), starts: vec![0], ..Default::default() };
    // Each ring's first point, and whether it is a single one on the axis.
    let mut rings = Vec::new();
    for &(radius, height) in profile {
        rings.push((mesh.points.len() as u32, radius == 0.0));
        let count = if radius == 0.0 { 1 } else { SIDES };
        for side in 0..count {
            let (sin, cos) = (f64::from(side) / f64::from(SIDES) * TAU).det_sin_cos();
            mesh.points.push([radius * cos, height, radius * sin]);
        }
    }
    let at = |(first, single): (u32, bool), side: u32| if single { first } else { first + side % SIDES };
    for (i, pair) in rings.windows(2).enumerate() {
        let [low, high] = [pair[0], pair[1]];
        for side in 0..SIDES {
            let mut corners = vec![at(low, side), at(high, side), at(high, side + 1), at(low, side + 1)];
            corners.dedup();
            if corners.first() == corners.last() {
                corners.pop();
            }
            mesh.corners.extend(corners);
            mesh.starts.push(mesh.corners.len() as u32);
            mesh.smooth.push(smooth(i));
        }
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
