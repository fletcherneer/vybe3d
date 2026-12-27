//! How a point on an object becomes a point in a texture's space, by Bryce's mapping modes
//! (`docs/formats/texture.md`, "Mapping scale"). Shared by the viewport's baked textures and
//! the ray tracer.

use glam::Vec3;
use vybe_core::material::PICTURE_REPEATS_PER_SCALE;
use vybe_core::mesh::Primitive;
use vybe_core::scene::DEFAULT_OBJECT_SCALE;

/// Texture-space units per unit of mapping space, before the texture's own scale, by Bryce's
/// mapping mode. Measured by matching the pattern size of every exactly reproduced texture in
/// the CD's material previews (a unit sphere); the medians per mode, rounded.
pub mod mapping_scale {
    /// Object Space and the modes vybe3d draws like it: per unit of the object's normalised
    /// coordinates (−1..1 across its widest side).
    pub const OBJECT: f64 = 0.33;
    /// World Space and World Top: per unit of a default-sized object's half width, so the
    /// pattern keeps its size and place in the world whatever the object does.
    /// Checked against `statue`'s checkered floor: its squares are within 3% of this.
    pub const WORLD: f64 = 0.5;
    /// Parametric, drawn in object space (a volume has no surface coordinates).
    pub const PARAMETRIC: f64 = 0.2;
}

/// Bryce's mapping modes (the texture's base block) that are measured in world units.
pub fn is_world_mapping(mapping: u32) -> bool {
    matches!(mapping, 1 | 4)
}

/// How an object-space point turns into mapping space: `(point − origin) · units`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MappingSpace {
    pub origin: Vec3,
    pub units: Vec3,
}

impl MappingSpace {
    /// The space for Bryce `mapping` mode on an object with these object-space bounds. World
    /// mappings ignore the object: give them world points.
    pub fn new(mapping: u32, (min, max): (Vec3, Vec3)) -> Self {
        if is_world_mapping(mapping) {
            // Bryce's world is left-handed, so its z runs the other way.
            let k = mapping_scale::WORLD as f32 / DEFAULT_OBJECT_SCALE;
            return Self {
                origin: Vec3::ZERO,
                units: Vec3::new(k, k, -k),
            };
        }
        let k = match mapping {
            2 | 3 => mapping_scale::PARAMETRIC,
            _ => mapping_scale::OBJECT,
        };
        let half = ((max - min).max_element() * 0.5).max(1e-6);
        Self {
            origin: (min + max) * 0.5,
            units: Vec3::splat(k as f32 / half),
        }
    }
}

impl MappingSpace {
    /// Turns a texture's bump gradient, found along the mapping's axes, to run along the
    /// points': a mirrored axis mirrors its slope too.
    pub fn orient(&self, gradient: &mut [f64; 3]) {
        for (g, units) in gradient.iter_mut().zip(self.units.to_array()) {
            *g *= f64::from(units.signum());
        }
    }
}

/// The object-space bounding box of some points (a unit box around the origin if empty).
pub fn bounds(points: &[Vec3]) -> (Vec3, Vec3) {
    let mut it = points.iter().copied().filter(|p| p.is_finite());
    let Some(first) = it.next() else {
        return (Vec3::splat(-1.0), Vec3::splat(1.0));
    };
    it.fold((first, first), |(lo, hi), p| (lo.min(p), hi.max(p)))
}

/// How a picture lies on an object: which way it's wrapped or projected, and how many times it
/// repeats. The ray tracer evaluates [`PictureFrame::uv`]; the viewport's shader does the same
/// from these fields (scene.wgsl, `picture_uv`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PictureFrame {
    pub kind: PictureWrap,
    /// An object-space point becomes `n = (p − center) · inverse_half`.
    pub center: Vec3,
    pub inverse_half: Vec3,
    /// For projections: the image coordinate is `n · 0.5 + offset`.
    pub offset: f32,
    /// Images across (u) and up (v).
    pub repeats: [f32; 2],
}

/// Parametric pictures wrap the shape's surface; other mappings project from one side. The
/// numbers are the shader's codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PictureWrap {
    /// Longitude and latitude.
    Sphere = 0,
    /// Around the y axis and up it (cylinders, cones, tori and other meshes).
    Cylinder = 1,
    /// The whole image on each face.
    Cube = 2,
    /// Across a flat shape's x and z.
    Flat = 3,
    /// Projected along z.
    Front = 4,
    /// Projected from above, for flat objects.
    Top = 5,
}

/// An object flatter than this (height over width) is projected on from above.
const FLAT_OBJECT: f32 = 1e-3;

impl PictureFrame {
    /// For a picture with Bryce `mapping` mode and `scale` on an object of this `shape` (`None`:
    /// not a basic shape) with these object-space bounds and object scale. `plane` marks an
    /// infinite plane, which tiles the picture over the world.
    pub fn new(
        mapping: u32,
        scale: [f64; 3],
        shape: Option<Primitive>,
        (min, max): (Vec3, Vec3),
        object_scale: Vec3,
        plane: bool,
    ) -> Self {
        let center = (min + max) * 0.5;
        let half = ((max - min) * 0.5).max(Vec3::splat(1e-6));
        // A zero scale shows the image once.
        let repeats = [scale[0], scale[1]].map(|s| match s {
            s if s.is_finite() && s != 0.0 => (s * PICTURE_REPEATS_PER_SCALE) as f32,
            _ => 1.0,
        });
        if plane || is_world_mapping(mapping) {
            // In the world's units: half a default-sized object's width each way per repeat.
            let units = object_scale.abs().max(Vec3::splat(1e-6)) / DEFAULT_OBJECT_SCALE
                * mapping_scale::WORLD as f32;
            return Self {
                kind: if plane {
                    PictureWrap::Top
                } else {
                    PictureWrap::Front
                },
                center: Vec3::ZERO,
                inverse_half: if plane {
                    Vec3::splat(1.0 / DEFAULT_OBJECT_SCALE)
                } else {
                    units
                },
                offset: 0.0,
                repeats,
            };
        }
        if matches!(mapping, 2 | 3) {
            let kind = match shape {
                Some(Primitive::Sphere) => PictureWrap::Sphere,
                Some(Primitive::Cube) => PictureWrap::Cube,
                Some(Primitive::Disc | Primitive::Square) => PictureWrap::Flat,
                _ => PictureWrap::Cylinder,
            };
            return Self {
                kind,
                center,
                inverse_half: half.recip(),
                offset: 0.5,
                repeats,
            };
        }
        Self {
            kind: if half.y < half.x.max(half.z) * FLAT_OBJECT {
                PictureWrap::Top
            } else {
                PictureWrap::Front
            },
            center,
            inverse_half: Vec3::splat(1.0 / half.max_element()),
            offset: 0.5,
            repeats,
        }
    }

    /// Where object-space point `p` falls, in images: `u` to the right, `v` upwards.
    pub fn uv(&self, p: Vec3) -> (f64, f64) {
        let n = (p - self.center) * self.inverse_half;
        // Starts a quarter turn round, which puts the Earth scene's continents where Bryce has
        // them.
        let around = (n.x.atan2(n.z) / std::f32::consts::TAU + 0.75).fract();
        let unit = |v: f32| (v + 1.0) * 0.5;
        // Caps and the top of a torus sit exactly on the image's edge, where filtering would
        // blend it with the opposite edge.
        let inside = |v: f32| v.clamp(PICTURE_EDGE, 1.0 - PICTURE_EDGE);
        let (u, v) = match self.kind {
            PictureWrap::Sphere => (
                around,
                inside(n.y.atan2(n.x.hypot(n.z)) / std::f32::consts::PI + 0.5),
            ),
            PictureWrap::Cylinder => (around, inside(unit(n.y))),
            // Each face reads the right way round seen from outside; the top with its back
            // edge (−z) up.
            PictureWrap::Cube => {
                let a = n.abs();
                if a.y >= a.x && a.y >= a.z {
                    (unit(n.x), unit(-n.z * n.y.signum()))
                } else if a.x >= a.z {
                    (unit(-n.z * n.x.signum()), unit(n.y))
                } else {
                    (unit(n.x * n.z.signum()), unit(n.y))
                }
            }
            PictureWrap::Flat => (unit(n.x), unit(-n.z)),
            PictureWrap::Front => (n.x * 0.5 + self.offset, n.y * 0.5 + self.offset),
            PictureWrap::Top => (n.x * 0.5 + self.offset, -n.z * 0.5 + self.offset),
        };
        (
            f64::from(u * self.repeats[0]),
            f64::from(v * self.repeats[1]),
        )
    }
}

/// How far inside the image's top and bottom edges wrapped pictures stay.
const PICTURE_EDGE: f32 = 1.0 / 512.0;

/// Where an object-space point falls in texture space: into mapping space, then scaled by the
/// texture's base-block scale.
pub fn texture_point(p: Vec3, space: &MappingSpace, scale: [f64; 3]) -> [f64; 3] {
    let m = (p - space.origin) * space.units;
    let s = scale.map(|v| if v.is_finite() && v != 0.0 { v } else { 1.0 });
    [
        f64::from(m.x) * s[0],
        f64::from(m.y) * s[1],
        f64::from(m.z) * s[2],
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bounds_cover_the_points() {
        let (lo, hi) = bounds(&[Vec3::new(1.0, -2.0, 3.0), Vec3::new(-1.0, 4.0, 0.0)]);
        assert_eq!(
            (lo, hi),
            (Vec3::new(-1.0, -2.0, 0.0), Vec3::new(1.0, 4.0, 3.0))
        );
        assert_eq!(bounds(&[]), (Vec3::splat(-1.0), Vec3::splat(1.0)));
        assert_eq!(
            bounds(&[Vec3::NAN, Vec3::ONE]),
            (Vec3::ONE, Vec3::ONE),
            "non-finite points are skipped"
        );
    }

    #[test]
    fn object_space_is_normalised_by_the_widest_side() {
        let b = (Vec3::new(-10.0, 0.0, -1.0), Vec3::new(10.0, 2.0, 1.0));
        let space = MappingSpace::new(0, b);
        let p = texture_point(Vec3::new(10.0, 1.0, 0.0), &space, [2.0, 1.0, 0.0]);
        assert!((p[0] - 2.0 * mapping_scale::OBJECT).abs() < 1e-6);
        assert_eq!(&p[1..], &[0.0, 0.0], "centred; a zero scale counts as 1");
        // The same shape at another size gets the same pattern.
        let small = MappingSpace::new(0, (b.0 / 10.0, b.1 / 10.0));
        let q = texture_point(Vec3::new(1.0, 0.1, 0.0), &small, [2.0, 1.0, 0.0]);
        assert!((q[0] - p[0]).abs() < 1e-6);
        // Parametric is drawn the same way at its own scale; unknown modes like Object Space.
        let par = MappingSpace::new(2, b);
        assert!((par.units.x * 10.0 - mapping_scale::PARAMETRIC as f32).abs() < 1e-6);
        assert_eq!(MappingSpace::new(99, b), space);
    }

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-5 && (a.1 - b.1).abs() < 1e-5
    }

    #[test]
    fn parametric_pictures_wrap_by_shape() {
        let b = (Vec3::splat(-1.0), Vec3::splat(1.0));
        // One image across the surface.
        let one = [1.0 / PICTURE_REPEATS_PER_SCALE; 3];
        let at = |shape, p| PictureFrame::new(2, one, Some(shape), b, Vec3::ONE, false).uv(p);
        // Around a sphere or cone, a quarter turn in at +x; up from the bottom.
        assert!(close(at(Primitive::Sphere, Vec3::Z), (0.75, 0.5)));
        let edge = f64::from(PICTURE_EDGE);
        assert!(close(at(Primitive::Sphere, Vec3::Y), (0.75, 1.0 - edge)));
        let rim = Vec3::new(-1.0, -1.0, 0.0);
        assert!(close(at(Primitive::Cone, rim), (0.5, edge)));
        // A cube's faces each take the whole image, reading the right way from outside: a
        // point right of and above the middle of each face, as seen facing it.
        for (p, face) in [
            (Vec3::new(0.5, 0.5, 1.0), "front"),
            (Vec3::new(1.0, 0.5, -0.5), "right"),
            (Vec3::new(-0.5, 0.5, -1.0), "back"),
            (Vec3::new(-1.0, 0.5, 0.5), "left"),
            (Vec3::new(0.5, 1.0, -0.5), "top"),
            (Vec3::new(0.5, -1.0, 0.5), "bottom"),
        ] {
            assert!(close(at(Primitive::Cube, p), (0.75, 0.75)), "{face}");
        }
        // A flat square, seen from above with its back edge up.
        let corner = Vec3::new(1.0, 0.0, -1.0);
        assert!(close(at(Primitive::Square, corner), (1.0, 1.0)));
    }

    #[test]
    fn wrapped_pictures_stay_off_the_top_and_bottom_edges() {
        for shape in [Primitive::Sphere, Primitive::Cylinder] {
            let frame = PictureFrame::new(
                2,
                [0.04; 3],
                Some(shape),
                (-Vec3::ONE, Vec3::ONE),
                Vec3::ONE,
                false,
            );
            for y in [-1.0, 1.0] {
                let v = frame.uv(Vec3::new(0.0, y, 0.0)).1;
                assert!(v > 0.0 && v < 1.0, "{shape:?} at {y}: {v}");
            }
        }
    }

    #[test]
    fn projected_pictures_fill_the_object_once_or_more() {
        let b = (Vec3::splat(-1.0), Vec3::splat(1.0));
        let scale = [2.0 / PICTURE_REPEATS_PER_SCALE, 0.0, 0.0];
        let front = PictureFrame::new(0, scale, None, b, Vec3::ONE, false);
        assert_eq!(
            (front.kind, front.repeats),
            (PictureWrap::Front, [2.0, 1.0])
        );
        assert!(close(front.uv(Vec3::new(-1.0, -1.0, 0.3)), (0.0, 0.0)));
        assert!(close(front.uv(Vec3::new(1.0, 1.0, -0.3)), (2.0, 1.0)));
        // A flat object is covered from above.
        let flat = (Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 0.0, 1.0));
        let top = PictureFrame::new(0, scale, None, flat, Vec3::ONE, false);
        assert_eq!(top.kind, PictureWrap::Top);
        assert!(close(top.uv(Vec3::new(1.0, 0.0, -1.0)), (2.0, 1.0)));
        // World mappings and planes keep their size in the world.
        let small = PictureFrame::new(1, scale, None, b, Vec3::splat(10.0), false);
        let big = PictureFrame::new(1, scale, None, b, Vec3::splat(20.0), false);
        assert!(close(big.uv(Vec3::X), (2.0 * small.uv(Vec3::X).0, 0.0)));
        let plane = PictureFrame::new(2, scale, None, b, Vec3::ONE, true);
        assert_eq!(plane.kind, PictureWrap::Top);
        assert!(close(plane.uv(Vec3::new(10.0, 0.0, -20.0)), (1.0, 1.0)));
        // A box with no size doesn't divide by zero.
        let none = (Vec3::ZERO, Vec3::ZERO);
        let (u, v) = PictureFrame::new(0, scale, None, none, Vec3::ONE, false).uv(Vec3::ZERO);
        assert!(u.is_finite() && v.is_finite());
    }

    #[test]
    fn a_mirrored_axis_mirrors_the_bump_slope() {
        let cube = (Vec3::splat(-1.0), Vec3::splat(1.0));
        let mut g = [1.0, 2.0, 3.0];
        MappingSpace::new(0, cube).orient(&mut g);
        assert_eq!(g, [1.0, 2.0, 3.0]);
        let world = (0..16).find(|&m| is_world_mapping(m)).unwrap();
        MappingSpace::new(world, cube).orient(&mut g);
        assert_eq!(g, [1.0, 2.0, -3.0]);
    }

    #[test]
    fn world_space_takes_world_points_whatever_the_object() {
        let b = (Vec3::splat(-1.0), Vec3::splat(1.0));
        let space = MappingSpace::new(1, b);
        // One default object's width from the origin, and z the other way, as in Bryce.
        let p = texture_point(Vec3::splat(DEFAULT_OBJECT_SCALE), &space, [1.0; 3]);
        let k = mapping_scale::WORLD;
        for (got, want) in p.into_iter().zip([k, k, -k]) {
            assert!((got - want).abs() < 1e-6, "{p:?}");
        }
        let elsewhere = (Vec3::splat(5.0), Vec3::splat(9.0));
        assert_eq!(MappingSpace::new(4, elsewhere), space);
    }
}
