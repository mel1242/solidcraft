//! A shape turned about an axis as a polygon mesh with a fixed number of sides: the plain round
//! parts (spheres, cylinders, capsules) that scene files name without writing their points.

use std::f64::consts::{PI, TAU};

use crate::det::DetMath;

/// A turned shape: its points, and its faces with the step of the profile each is on.
pub type Turned = (Vec<[f64; 3]>, Vec<(usize, Vec<u32>)>);

/// The half circle of `radius` from the bottom to the top in `steps` equal steps, as (distance from
/// the axis, height). Its lower half is about the height `low` and its upper one about `high`, with
/// a straight wall between when they differ.
#[must_use]
pub fn half_circle(radius: f64, steps: u32, low: f64, high: f64) -> Vec<(f64, f64)> {
    let mut out = Vec::new();
    for step in 0..=steps {
        let (sin, cos) = ((f64::from(step) / f64::from(steps.max(1)) - 0.5) * PI).det_sin_cos();
        // The ends are on the axis, whatever the last digit of the cosine is.
        let away = if step == 0 || step == steps {
            0.0
        } else {
            radius * cos
        };
        if step == steps / 2 && low != high {
            out.push((radius, low));
        }
        let about = if step < steps / 2 { low } else { high };
        out.push((away, about + radius * sin));
    }
    out
}

/// `profile`, (distance from the axis, height) from the bottom up, turned about Y with `sides`
/// sides; seen along Y from the top, the faces go round from Z to X, so they look outwards in a
/// left-handed frame. A point of the profile on the axis is one point of the mesh.
#[must_use]
pub fn lathe(profile: &[(f64, f64)], sides: u32) -> Turned {
    let (mut points, mut faces) = (Vec::new(), Vec::new());
    // Each ring's first point, and whether it is a single one on the axis.
    let mut rings: Vec<(u32, bool)> = Vec::with_capacity(profile.len());
    for &(radius, height) in profile {
        rings.push((points.len() as u32, radius == 0.0));
        for side in 0..if radius == 0.0 { 1 } else { sides } {
            let (sin, cos) = (f64::from(side) / f64::from(sides) * TAU).det_sin_cos();
            points.push([radius * cos, height, radius * sin]);
        }
    }
    let at = |(first, single): (u32, bool), side: u32| {
        if single { first } else { first + side % sides }
    };
    for (step, pair) in rings.windows(2).enumerate() {
        let &[low, high] = pair else { continue };
        for side in 0..sides {
            let mut corners = vec![
                at(low, side),
                at(high, side),
                at(high, side + 1),
                at(low, side + 1),
            ];
            corners.dedup();
            if corners.first() == corners.last() {
                corners.pop();
            }
            faces.push((step, corners));
        }
    }
    (points, faces)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::polygon_shell::is_closed;
    use crate::vector::{cross, dot};

    fn volume((points, faces): &Turned) -> f64 {
        let at = |i: u32| points[i as usize];
        let cone = |a, b, c| dot(at(a), cross(at(b), at(c))) / 6.0;
        let face = |f: &Vec<u32>| {
            (2..f.len())
                .map(|i| cone(f[0], f[i - 1], f[i]))
                .sum::<f64>()
        };
        faces.iter().map(|(_, f)| face(f)).sum()
    }

    fn closed((points, faces): &Turned) -> bool {
        let mut starts = vec![0u32];
        let mut corners = Vec::new();
        for (_, face) in faces {
            corners.extend(face);
            starts.push(corners.len() as u32);
        }
        is_closed(points, &starts, &corners, |_| true)
    }

    #[test]
    fn a_turned_line_is_a_prism_with_its_caps() {
        let prism = lathe(&[(0.0, -1.0), (0.5, -1.0), (0.5, 1.0), (0.0, 1.0)], 32);
        assert_eq!((prism.0.len(), prism.1.len()), (2 + 2 * 32, 3 * 32));
        assert_eq!(prism.1.iter().filter(|(step, _)| *step == 1).count(), 32);
        // A regular polygon of n sides has the area n/2 r² sin(2π/n).
        let area = 16.0 * 0.25 * crate::det::sin(TAU / 32.0);
        assert!((volume(&prism).abs() - 2.0 * area).abs() < 1e-12);
        assert!(closed(&prism));
    }

    #[test]
    fn a_half_circle_turns_into_a_ball_and_a_raised_one_into_a_capsule() {
        let ball = half_circle(0.5, 16, 0.0, 0.0);
        assert_eq!(
            (ball.len(), ball[0], ball[16]),
            (17, (0.0, -0.5), (0.0, 0.5))
        );
        for &(x, y) in &ball {
            assert!((crate::det::hypot(x, y) - 0.5).abs() < 1e-15);
        }
        let capsule = half_circle(0.5, 16, -0.5, 0.5);
        assert_eq!(
            (capsule.len(), capsule[8], capsule[9]),
            (18, (0.5, -0.5), (0.5, 0.5))
        );
        let (ball, capsule) = (lathe(&ball, 32), lathe(&capsule, 32));
        assert!(closed(&ball) && closed(&capsule));
        // The capsule is the ball with a prism of its widest ring, 1 high, between its halves.
        let ring = 16.0 * 0.25 * crate::det::sin(TAU / 32.0);
        assert!((volume(&capsule).abs() - volume(&ball).abs() - ring).abs() < 1e-12);
        assert_eq!(volume(&ball).signum(), volume(&capsule).signum());
    }
}
