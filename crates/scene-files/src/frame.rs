//! The coordinate systems scenes are written in and read from. A scene's own is SolidCraft's:
//! millimetres, right-handed, X to the right, Y away from the viewer, Z up.

use cad_geom::affine::{self, Matrix};

/// A coordinate system: where SolidCraft's X, Y and Z axes point in it, and how long its unit is.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Frame {
    axes: [[f64; 3]; 3],
    /// Millimetres in one of its units.
    unit: f64,
}

impl Frame {
    /// Blender's: right-handed, Z up, the viewer in front of -Y, in metres.
    pub const BLENDER: Self = Self { axes: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]], unit: 1000.0 };
    /// glTF's, and FBX's usual one: right-handed, Y up, the viewer in front of Z, in metres.
    pub const Y_UP: Self = Self { axes: [[1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]], unit: 1000.0 };
    /// Unity's: left-handed, Y up, a model looking along Z, in metres. It is [`Self::Y_UP`] with X
    /// turned over, which is how Unity reads an FBX file.
    pub const UNITY: Self = Self { axes: [[-1.0, 0.0, 0.0], [0.0, 0.0, -1.0], [0.0, 1.0, 0.0]], unit: 1000.0 };

    /// The change from a scene's frame to this one.
    pub fn from_scene(self) -> Matrix {
        affine::from_axes(self.axes.map(|row| row.map(|v| v / self.unit)), [0.0; 3])
    }

    /// The change from this frame to a scene's.
    pub fn to_scene(self) -> Matrix {
        let [[a, b, c], [d, e, f], [g, h, i]] = self.axes;
        affine::from_axes([[a, d, g], [b, e, h], [c, f, i]].map(|row| row.map(|v| v * self.unit)), [0.0; 3])
    }

    /// The same directions with another unit, `unit` millimetres long.
    pub fn in_units_of(self, unit: f64) -> Self {
        Self { unit, ..self }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 1 m to the right, 2 m away and 3 m up, in each program's own coordinates.
    #[test]
    fn a_point_is_where_each_program_has_it() {
        let point = [1000.0, 2000.0, 3000.0];
        for (frame, there, hand) in
            [(Frame::BLENDER, [1.0, 2.0, 3.0], 1.0), (Frame::Y_UP, [1.0, 3.0, -2.0], 1.0), (Frame::UNITY, [-1.0, 3.0, -2.0], -1.0)]
        {
            assert_eq!(affine::apply_point(&frame.from_scene(), point), there);
            assert_eq!(affine::apply_point(&frame.to_scene(), there), point);
            assert_eq!(affine::linear_determinant(&frame.from_scene()).signum(), hand);
        }
        assert_eq!(affine::apply_point(&Frame::BLENDER.in_units_of(10.0).from_scene(), point), [100.0, 200.0, 300.0]);
    }
}
