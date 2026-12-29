//! Placements given as a translation, a rotation and a scale along the rotated axes, as scene
//! files (FBX, Blender, Unity) store them, to and from the row-vector map of [`crate::affine`].
//!
//! The parts apply in the order scale, rotation, translation. A rotation is a unit quaternion
//! `[w, x, y, z]` or three angles about the fixed axes with the order they are applied in.

use crate::affine::{self, IDENTITY, Matrix};
use crate::det::DetMath;
use crate::vector;

/// A rotation quaternion shorter than this names no rotation.
const MIN_QUATERNION: f64 = 1e-12;

/// The order three axis turns are applied in: `Xyz` turns about X first, then Y, then Z.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TurnOrder {
    /// X, then Y, then Z.
    Xyz,
    /// X, then Z, then Y.
    Xzy,
    /// Y, then X, then Z.
    Yxz,
    /// Y, then Z, then X.
    Yzx,
    /// Z, then X, then Y.
    Zxy,
    /// Z, then Y, then X.
    Zyx,
}

impl TurnOrder {
    /// The axes (0 to 2 for X to Z), first applied first.
    #[must_use]
    pub const fn axes(self) -> [usize; 3] {
        match self {
            Self::Xyz => [0, 1, 2],
            Self::Xzy => [0, 2, 1],
            Self::Yxz => [1, 0, 2],
            Self::Yzx => [1, 2, 0],
            Self::Zxy => [2, 0, 1],
            Self::Zyx => [2, 1, 0],
        }
    }
}

/// A placement in parts: `scale` along the axes, then `rotation`, then `translation`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trs {
    /// Where the origin goes.
    pub translation: [f64; 3],
    /// The unit quaternion `[w, x, y, z]`.
    pub rotation: [f64; 4],
    /// The factor along each axis before the rotation; a mirrored placement has a negative X.
    pub scale: [f64; 3],
}

impl Trs {
    /// The placement that moves nothing.
    pub const IDENTITY: Self = Self {
        translation: [0.0; 3],
        rotation: [1.0, 0.0, 0.0, 0.0],
        scale: [1.0; 3],
    };

    /// The parts as one map; `None` when a number is not finite or the quaternion is zero.
    #[must_use]
    pub fn matrix(&self) -> Option<Matrix> {
        let turn = quaternion_matrix(self.rotation)?;
        let m = affine::concat(
            &affine::concat(&scale_matrix(self.scale), &turn),
            &affine::translation_of(self.translation),
        );
        m.as_flattened().iter().all(|x| x.is_finite()).then_some(m)
    }

    /// The parts of `m`, or `None` when it shears: two of its axes' images meet at an angle whose
    /// cosine is over `max_cosine`, so no rotation and scale make it. An axis `m` flattens to
    /// nothing gets the scale 0 and a direction square to the others.
    #[must_use]
    pub fn of(m: &Matrix, max_cosine: f64) -> Option<Self> {
        if !m.as_flattened().iter().all(|x| x.is_finite()) {
            return None;
        }
        let [x, y, z, translation] = images(m);
        let parts = [x, y, z].map(vector::length_and_unit);
        let [ux, uy, uz] = parts.map(|part| part.map(|(_, unit)| unit));
        let mut scale = parts.map(|part| part.map_or(0.0, |(length, _)| length));
        for (a, b) in [(ux, uy), (uy, uz), (uz, ux)] {
            if let (Some(a), Some(b)) = (a, b)
                && vector::dot(a, b).abs() > max_cosine
            {
                return None;
            }
        }
        // Each missing direction from the two it is square to, or from any one direction.
        let x = missing(ux, uy, uz, [1.0, 0.0, 0.0])?;
        let y = missing(uy, uz, Some(x), [0.0, 1.0, 0.0])?;
        let z = missing(uz, Some(x), Some(y), [0.0, 0.0, 1.0])?;
        let mirrored = vector::triple_product(x, y, z) < 0.0;
        let x = if mirrored { vector::scaled(x, -1.0) } else { x };
        if mirrored {
            scale[0] = -scale[0];
        }
        Some(Self {
            translation,
            rotation: matrix_quaternion(&affine::from_axes([x, y, z], [0.0; 3])),
            scale,
        })
    }
}

/// The images of the X, Y and Z axes under `m`, and its translation.
const fn images(m: &Matrix) -> [[f64; 3]; 4] {
    [
        [m[0][0], m[0][1], m[0][2]],
        [m[1][0], m[1][1], m[1][2]],
        [m[2][0], m[2][1], m[2][2]],
        [m[3][0], m[3][1], m[3][2]],
    ]
}

/// `known`, else a unit direction square to those of `next` and `after` that are known (their
/// cross product when both are), else `fallback`.
fn missing(
    known: Option<[f64; 3]>,
    next: Option<[f64; 3]>,
    after: Option<[f64; 3]>,
    fallback: [f64; 3],
) -> Option<[f64; 3]> {
    if known.is_some() {
        return known;
    }
    match (next, after) {
        (Some(u), Some(v)) => vector::length_and_unit(vector::cross(u, v)).map(|(_, unit)| unit),
        (Some(u), None) | (None, Some(u)) => any_square_to(u),
        (None, None) => Some(fallback),
    }
}

/// A unit direction square to the unit direction `u`.
fn any_square_to(u: [f64; 3]) -> Option<[f64; 3]> {
    let least = if u[0].abs() <= u[1].abs() && u[0].abs() <= u[2].abs() {
        [1.0, 0.0, 0.0]
    } else if u[1].abs() <= u[2].abs() {
        [0.0, 1.0, 0.0]
    } else {
        [0.0, 0.0, 1.0]
    };
    vector::unit(vector::cross(u, least))
}

/// The scale by `factors` along the axes, about the origin.
#[must_use]
pub const fn scale_matrix(factors: [f64; 3]) -> Matrix {
    let mut m = IDENTITY;
    m[0][0] = factors[0];
    m[1][1] = factors[1];
    m[2][2] = factors[2];
    m
}

/// The turn by `angle` (radians, anticlockwise seen from the axis's tip) about axis 0, 1 or 2
/// (X, Y or Z) through the origin; another axis turns nothing.
#[must_use]
pub fn axis_turn(axis: usize, angle: f64) -> Matrix {
    let (s, c) = angle.det_sin_cos();
    let axes = match axis {
        0 => [[1.0, 0.0, 0.0], [0.0, c, s], [0.0, -s, c]],
        1 => [[c, 0.0, -s], [0.0, 1.0, 0.0], [s, 0.0, c]],
        2 => [[c, s, 0.0], [-s, c, 0.0], [0.0, 0.0, 1.0]],
        _ => return IDENTITY,
    };
    affine::from_axes(axes, [0.0; 3])
}

/// The turns by `angles` (radians, about X, Y and Z) applied one after another in `order`.
#[must_use]
pub fn turns_matrix(angles: [f64; 3], order: TurnOrder) -> Matrix {
    order.axes().into_iter().fold(IDENTITY, |m, axis| {
        let angle = angles.get(axis).copied().unwrap_or(0.0);
        affine::concat(&m, &axis_turn(axis, angle))
    })
}

/// The rotation of the quaternion `[w, x, y, z]`, whatever its length; `None` when it is zero or
/// not finite.
#[must_use]
pub fn quaternion_matrix(q: [f64; 4]) -> Option<Matrix> {
    let norm = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    if !norm.is_finite() || norm < MIN_QUATERNION {
        return None;
    }
    let [w, x, y, z] = q.map(|v| v / norm);
    let mut m = IDENTITY;
    m[0][0] = 1.0 - 2.0 * (y * y + z * z);
    m[0][1] = 2.0 * (x * y + z * w);
    m[0][2] = 2.0 * (x * z - y * w);
    m[1][0] = 2.0 * (x * y - z * w);
    m[1][1] = 1.0 - 2.0 * (x * x + z * z);
    m[1][2] = 2.0 * (y * z + x * w);
    m[2][0] = 2.0 * (x * z + y * w);
    m[2][1] = 2.0 * (y * z - x * w);
    m[2][2] = 1.0 - 2.0 * (x * x + y * y);
    Some(m)
}

/// The unit quaternion `[w, x, y, z]`, `w` not negative, of the rotation in `m`'s linear part.
#[must_use]
pub fn matrix_quaternion(m: &Matrix) -> [f64; 4] {
    let [[xx, xy, xz], [yx, yy, yz], [zx, zy, zz], _] = images(m);
    // Four times the square of each component; the largest gives the one to divide by.
    let squares = [
        1.0 + xx + yy + zz,
        1.0 + xx - yy - zz,
        1.0 - xx + yy - zz,
        1.0 - xx - yy + zz,
    ];
    let largest = squares.iter().copied().fold(0.0, f64::max);
    let s = 2.0 * vector::non_negative_sqrt(largest);
    if s <= 0.0 {
        return [1.0, 0.0, 0.0, 0.0];
    }
    let q = if largest == squares[0] {
        [s / 4.0, (yz - zy) / s, (zx - xz) / s, (xy - yx) / s]
    } else if largest == squares[1] {
        [(yz - zy) / s, s / 4.0, (xy + yx) / s, (xz + zx) / s]
    } else if largest == squares[2] {
        [(zx - xz) / s, (xy + yx) / s, s / 4.0, (yz + zy) / s]
    } else {
        [(xy - yx) / s, (xz + zx) / s, (yz + zy) / s, s / 4.0]
    };
    let norm = q.iter().map(|v| v * v).sum::<f64>().sqrt();
    let sign = if q[0] < 0.0 { -1.0 } else { 1.0 };
    q.map(|v| sign * v / norm)
}

/// The angles (radians) about X, Y and Z that, applied in that order, make the rotation in `m`'s
/// linear part. Where Y is a quarter turn, X and Z turn about one line and X takes all of it.
#[must_use]
pub fn matrix_turns_xyz(m: &Matrix) -> [f64; 3] {
    let flat = m[0][0].det_hypot(m[0][1]);
    let y = (-m[0][2]).det_atan2(flat);
    if flat > 1e-9 {
        [m[1][2].det_atan2(m[2][2]), y, m[0][1].det_atan2(m[0][0])]
    } else {
        [(-m[2][1]).det_atan2(m[1][1]), y, 0.0]
    }
}

/// The inverse of an affine map; `None` when it flattens space or a number is not finite.
#[must_use]
pub fn inverse(m: &Matrix) -> Option<Matrix> {
    let [x, y, z, t] = images(m);
    let det = vector::triple_product(x, y, z);
    if !det.is_finite() || det == 0.0 {
        return None;
    }
    let (a, b, c) = (
        vector::cross(y, z),
        vector::cross(z, x),
        vector::cross(x, y),
    );
    let axes = [[a[0], b[0], c[0]], [a[1], b[1], c[1]], [a[2], b[2], c[2]]];
    let turn = affine::from_axes(axes.map(|axis| axis.map(|v| v / det)), [0.0; 3]);
    let back = affine::apply_point(&turn, t);
    let out = affine::concat(&turn, &affine::translation_of(back.map(|v| -v)));
    out.as_flattened()
        .iter()
        .all(|v| v.is_finite())
        .then_some(out)
}

/// `m`, a map between points of an old frame, as the same map between points of the frame that
/// `change` takes the old one to: `change⁻¹`, then `m`, then `change`. `None` when `change`
/// flattens space.
#[must_use]
pub fn in_frame(m: &Matrix, change: &Matrix) -> Option<Matrix> {
    Some(affine::concat(
        &affine::concat(&inverse(change)?, m),
        change,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::f64::consts::{FRAC_PI_2, PI};

    fn close(a: &Matrix, b: &Matrix) {
        for (x, y) in a.as_flattened().iter().zip(b.as_flattened()) {
            assert!((x - y).abs() < 1e-12, "{a:?}\n{b:?}");
        }
    }

    #[test]
    fn a_quarter_turn_takes_each_axis_to_the_next() {
        for (axis, from, to) in [
            (0, [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]),
            (1, [0.0, 0.0, 1.0], [1.0, 0.0, 0.0]),
            (2, [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ] {
            let got = affine::apply_point(&axis_turn(axis, FRAC_PI_2), from);
            for (a, b) in got.iter().zip(to) {
                assert!((a - b).abs() < 1e-15, "axis {axis}: {got:?}");
            }
        }
    }

    #[test]
    fn turn_orders_apply_the_first_axis_first() {
        // Y is first turned about X onto Z, then about Z, which leaves it there.
        let m = turns_matrix([FRAC_PI_2, 0.0, FRAC_PI_2], TurnOrder::Xyz);
        let p = affine::apply_point(&m, [0.0, 1.0, 0.0]);
        assert!((p[2] - 1.0).abs() < 1e-15, "{p:?}");
        // The other way round Z takes Y to -X, which X leaves there.
        let m = turns_matrix([FRAC_PI_2, 0.0, FRAC_PI_2], TurnOrder::Zyx);
        let p = affine::apply_point(&m, [0.0, 1.0, 0.0]);
        assert!((p[0] + 1.0).abs() < 1e-15, "{p:?}");
    }

    #[test]
    fn quaternions_angles_and_maps_name_the_same_rotation() {
        for x in [-3.0, -1.2, 0.0, 0.4, PI] {
            for y in [-FRAC_PI_2, -0.7, 0.0, 1.1, FRAC_PI_2] {
                for z in [-2.5, 0.0, 0.9, PI] {
                    let m = turns_matrix([x, y, z], TurnOrder::Xyz);
                    let q = matrix_quaternion(&m);
                    assert!(q[0] >= 0.0);
                    close(&quaternion_matrix(q).unwrap(), &m);
                    close(&turns_matrix(matrix_turns_xyz(&m), TurnOrder::Xyz), &m);
                }
            }
        }
        assert_eq!(quaternion_matrix([0.0; 4]), None);
        assert_eq!(quaternion_matrix([f64::NAN, 0.0, 0.0, 1.0]), None);
    }

    #[test]
    fn a_placement_splits_into_its_parts_and_back() {
        for scale in [
            [1e-9, 1e-7, 1e-8],
            [2.0, 3.0, 0.5],
            [-1.0, 1.0, 1.0],
            [-2.0, -3.0, -4.0],
            [1.0, 0.0, 2.0],
            [0.0; 3],
        ] {
            let m = affine::concat(
                &affine::concat(
                    &scale_matrix(scale),
                    &turns_matrix([0.3, -0.8, 2.1], TurnOrder::Yzx),
                ),
                &affine::translation_of([5.0, -6.0, 7.0]),
            );
            let parts = Trs::of(&m, 1e-9).unwrap();
            close(&parts.matrix().unwrap(), &m);
        }
        // A turned stretch of a turned part shears it.
        let sheared = affine::concat(&axis_turn(2, 0.5), &scale_matrix([1.0, 2.0, 1.0]));
        assert_eq!(Trs::of(&sheared, 1e-6), None);
        assert_eq!(Trs::of(&[[f64::NAN; 4]; 4], 1e-6), None);
    }

    #[test]
    fn an_inverse_undoes_the_map_and_a_flat_one_has_none() {
        let m = affine::concat(
            &affine::concat(
                &scale_matrix([2.0, -3.0, 0.25]),
                &turns_matrix([0.3, -0.8, 2.1], TurnOrder::Xyz),
            ),
            &affine::translation_of([5.0, -6.0, 7.0]),
        );
        close(&affine::concat(&m, &inverse(&m).unwrap()), &IDENTITY);
        close(&affine::concat(&inverse(&m).unwrap(), &m), &IDENTITY);
        assert_eq!(inverse(&scale_matrix([1.0, 0.0, 1.0])), None);
    }

    #[test]
    fn a_map_in_another_frame_moves_the_same_points() {
        let change = affine::concat(&axis_turn(0, FRAC_PI_2), &scale_matrix([10.0, 10.0, -10.0]));
        let m = affine::concat(&axis_turn(1, 0.7), &affine::translation_of([1.0, 2.0, 3.0]));
        let there = in_frame(&m, &change).unwrap();
        let p = [0.5, -4.0, 2.0];
        let a = affine::apply_point(&change, affine::apply_point(&m, p));
        let b = affine::apply_point(&there, affine::apply_point(&change, p));
        for (x, y) in a.iter().zip(b) {
            assert!((x - y).abs() < 1e-12);
        }
    }
}
