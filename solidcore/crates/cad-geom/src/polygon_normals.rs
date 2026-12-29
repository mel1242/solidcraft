//! Shading normals of a polygon mesh whose faces are each smooth or flat, and whose edges may
//! break the shading of the smooth ones.

use std::collections::BTreeMap;

use crate::vector;

/// The area vector of a polygon: its direction is the side it turns anticlockwise on, and its
/// length twice the polygon's area (exact for a flat one).
#[must_use]
pub fn area_vector(points: &[[f64; 3]]) -> [f64; 3] {
    let Some((&origin, rest)) = points.split_first() else {
        return [0.0; 3];
    };
    rest.windows(2).fold([0.0; 3], |sum, pair| match pair {
        [a, b] => vector::add(
            sum,
            vector::cross(vector::sub(*a, origin), vector::sub(*b, origin)),
        ),
        _ => sum,
    })
}

/// A unit normal for each corner. `starts` says where each face's corners begin in `corners` and,
/// last, where they end; `smooth` says which faces are smooth (a face it leaves out is flat). A
/// flat face's corners have the face's normal; a smooth face's have the mean, weighted by area, of
/// the smooth faces at the corner's point. A corner no direction can be given for gets Z.
#[must_use]
pub fn corner_normals(
    points: &[[f64; 3]],
    starts: &[u32],
    corners: &[u32],
    smooth: &[bool],
) -> Vec<[f64; 3]> {
    let faces: Vec<&[u32]> = starts
        .iter()
        .zip(starts.iter().skip(1))
        .map(|(&a, &b)| corners.get(a as usize..b as usize).unwrap_or_default())
        .collect();
    let areas: Vec<[f64; 3]> = faces
        .iter()
        .map(|face| {
            let at: Vec<[f64; 3]> = face
                .iter()
                .filter_map(|&p| points.get(p as usize).copied())
                .collect();
            area_vector(&at)
        })
        .collect();
    let is_smooth = |i: usize| smooth.get(i).copied().unwrap_or(false);
    let mut sums = vec![[0.0; 3]; points.len()];
    for (i, (face, area)) in faces.iter().zip(&areas).enumerate() {
        if !is_smooth(i) {
            continue;
        }
        for &p in *face {
            if let Some(sum) = sums.get_mut(p as usize) {
                *sum = vector::add(*sum, *area);
            }
        }
    }
    let mut out = Vec::with_capacity(corners.len());
    for (i, (face, area)) in faces.iter().zip(&areas).enumerate() {
        for &p in *face {
            let shared = sums.get(p as usize).filter(|_| is_smooth(i));
            let direction = |v: &[f64; 3]| vector::length_and_unit(*v).map(|(_, unit)| unit);
            let normal = shared.and_then(direction).or_else(|| direction(area));
            out.push(normal.unwrap_or([0.0, 0.0, 1.0]));
        }
    }
    out
}

/// The sides at each edge, named by its points, lower first: the corner at the lower point, the
/// one at the higher, and the corner the side starts at.
fn edges(starts: &[u32], corners: &[u32]) -> BTreeMap<(u32, u32), Vec<[usize; 3]>> {
    let mut edges: BTreeMap<(u32, u32), Vec<[usize; 3]>> = BTreeMap::new();
    for (&from, &to) in starts.iter().zip(starts.iter().skip(1)) {
        for at in from..to {
            let next = if at + 1 < to { at + 1 } else { from };
            let (at, next) = (at as usize, next as usize);
            let (Some(&a), Some(&b)) = (corners.get(at), corners.get(next)) else {
                continue;
            };
            let side = if a <= b {
                [at, next, at]
            } else {
                [next, at, at]
            };
            edges.entry((a.min(b), a.max(b))).or_default().push(side);
        }
    }
    edges
}

/// The corner that stands for `at`'s group, shortening the way to it for the next time.
fn root(group: &mut [usize], mut at: usize) -> usize {
    while let Some(&up) = group.get(at) {
        if up == at {
            break;
        }
        let over = group.get(up).copied().unwrap_or(up);
        if let Some(slot) = group.get_mut(at) {
            *slot = over;
        }
        at = over;
    }
    at
}

/// [`corner_normals`] of a mesh whose shading breaks at some edges. `sharp` says so of the side
/// from each corner to its face's next one; an edge is sharp when either of its sides is. A smooth
/// face's corner has the mean of the smooth faces reached round its point without crossing a sharp
/// edge.
#[must_use]
pub fn split_corner_normals(
    points: &[[f64; 3]],
    starts: &[u32],
    corners: &[u32],
    smooth: &[bool],
    sharp: &[bool],
) -> Vec<[f64; 3]> {
    let is_smooth = |face: usize| smooth.get(face).copied().unwrap_or(false);
    let mut face_of = Vec::with_capacity(corners.len());
    for (face, (&from, &to)) in starts.iter().zip(starts.iter().skip(1)).enumerate() {
        face_of.extend((from..to).map(|_| face));
    }
    let smooth_corner = |c: usize| face_of.get(c).copied().is_some_and(is_smooth);
    // The corners that share a normal, each pointing at another of its group or itself.
    let mut group: Vec<usize> = (0..corners.len()).collect();
    for sides in edges(starts, corners).values() {
        if sides
            .iter()
            .any(|[_, _, side]| sharp.get(*side).copied().unwrap_or(false))
        {
            continue;
        }
        let mut sides = sides.iter().filter(|[low, _, _]| smooth_corner(*low));
        let Some([low, high, _]) = sides.next() else {
            continue;
        };
        for [other_low, other_high, _] in sides {
            for (a, b) in [(*low, *other_low), (*high, *other_high)] {
                let (a, b) = (root(&mut group, a), root(&mut group, b));
                if let Some(slot) = group.get_mut(b) {
                    *slot = a;
                }
            }
        }
    }
    let flat = corner_normals(points, starts, corners, &[]);
    let mut sums = vec![[0.0; 3]; corners.len()];
    for (&from, &to) in starts.iter().zip(starts.iter().skip(1)) {
        let face = corners.get(from as usize..to as usize).unwrap_or_default();
        let at: Vec<[f64; 3]> = face
            .iter()
            .filter_map(|&p| points.get(p as usize).copied())
            .collect();
        let area = area_vector(&at);
        for corner in from as usize..to as usize {
            let at = root(&mut group, corner);
            if let Some(sum) = sums.get_mut(at) {
                *sum = vector::add(*sum, area);
            }
        }
    }
    flat.into_iter()
        .enumerate()
        .map(|(corner, own)| {
            if !smooth_corner(corner) {
                return own;
            }
            let at = root(&mut group, corner);
            let sum = sums.get(at).copied().unwrap_or_default();
            vector::length_and_unit(sum).map_or(own, |(_, unit)| unit)
        })
        .collect()
}

/// Where the shading `normals` give, one for each corner, breaks: for the side from each corner to
/// its face's next one, whether the faces at that edge have normals further apart than the angle
/// with cosine `cosine` at either of its ends.
#[must_use]
pub fn sharp_sides(
    starts: &[u32],
    corners: &[u32],
    normals: &[[f64; 3]],
    cosine: f64,
) -> Vec<bool> {
    let mut sharp = vec![false; corners.len()];
    let apart = |a: usize, b: usize| match (normals.get(a), normals.get(b)) {
        (Some(a), Some(b)) => vector::dot(*a, *b) < cosine,
        _ => false,
    };
    for sides in edges(starts, corners).values() {
        let Some(([low, high, _], others)) = sides.split_first() else {
            continue;
        };
        if others
            .iter()
            .any(|[a, b, _]| apart(*low, *a) || apart(*high, *b))
        {
            for [_, _, side] in sides {
                if let Some(slot) = sharp.get_mut(*side) {
                    *slot = true;
                }
            }
        }
    }
    sharp
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_area_vector_is_twice_the_area_on_the_anticlockwise_side() {
        let square = [[0.0; 3], [3.0, 0.0, 0.0], [3.0, 2.0, 0.0], [0.0, 2.0, 0.0]];
        assert_eq!(area_vector(&square), [0.0, 0.0, 12.0]);
        assert_eq!(area_vector(&[]), [0.0; 3]);
    }

    /// A 1 x 1 floor and a 1 x 3 wall sharing an edge: their areas weigh the smooth normal.
    #[test]
    fn smooth_faces_share_their_edge_and_flat_ones_keep_their_own() {
        let points = [
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 1.0, 3.0],
            [0.0, 1.0, 3.0],
        ];
        let (starts, corners) = ([0, 4, 8], [0, 1, 2, 3, 3, 2, 4, 5]);
        let flat = corner_normals(&points, &starts, &corners, &[]);
        assert_eq!(flat[2], [0.0, 0.0, 1.0]);
        assert_eq!(flat[5], [0.0, -1.0, 0.0]);
        let both = corner_normals(&points, &starts, &corners, &[true, true]);
        let ten = 10.0_f64.sqrt();
        for at in [2, 3, 4, 5] {
            assert!(
                (both[at][1] + 3.0 / ten).abs() < 1e-15 && (both[at][2] - 1.0 / ten).abs() < 1e-15
            );
        }
        assert_eq!(both[0], [0.0, 0.0, 1.0]);
        let one = corner_normals(&points, &starts, &corners, &[true, false]);
        assert_eq!((one[2], one[5]), ([0.0, 0.0, 1.0], [0.0, -1.0, 0.0]));
    }

    /// A roof of two slopes on a wall, the ridge smooth and the eaves sharp: the slopes share a
    /// normal along the ridge, and the wall keeps its own.
    #[test]
    fn a_sharp_edge_breaks_the_shading_of_smooth_faces() {
        let points = [
            [0.0, 0.0, 0.0],
            [2.0, 0.0, 0.0],
            [2.0, 1.0, 1.0],
            [0.0, 1.0, 1.0],
            [2.0, 2.0, 0.0],
            [0.0, 2.0, 0.0],
            [2.0, 0.0, -5.0],
            [0.0, 0.0, -5.0],
        ];
        let starts = [0, 4, 8, 12];
        let corners = [0, 1, 2, 3, 3, 2, 4, 5, 7, 6, 1, 0];
        let smooth = [true; 3];
        let mut sharp = [false; 12];
        // The side from corner 10 (point 1) to corner 11 (point 0): one of the edge's two.
        sharp[10] = true;
        let normals = split_corner_normals(&points, &starts, &corners, &smooth, &sharp);
        let near = |a: [f64; 3], b: [f64; 3]| vector::dot(a, b) > 1.0 - 1e-12;
        let half = 0.5_f64.sqrt();
        for ridge in [2, 3, 4, 5] {
            assert!(near(normals[ridge], [0.0, 0.0, 1.0]), "{normals:?}");
        }
        for eaves in [0, 1] {
            assert!(near(normals[eaves], [0.0, -half, half]), "{normals:?}");
        }
        for wall in 8..12 {
            assert!(near(normals[wall], [0.0, -1.0, 0.0]), "{normals:?}");
        }
        // Without a sharp edge they are the plain ones, and back from the normals comes the edge.
        let plain = corner_normals(&points, &starts, &corners, &smooth);
        let unbroken = split_corner_normals(&points, &starts, &corners, &smooth, &[]);
        assert!(plain.iter().zip(&unbroken).all(|(a, b)| near(*a, *b)));
        let found = sharp_sides(&starts, &corners, &normals, 0.999);
        let at: Vec<usize> = (0..12).filter(|i| found[*i]).collect();
        assert_eq!(at, [0, 10]);
        assert!(
            sharp_sides(&starts, &corners, &plain, 0.999)
                .iter()
                .all(|s| !s)
        );
    }
}
