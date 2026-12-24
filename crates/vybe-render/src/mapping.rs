//! How a point on an object becomes a point in a texture's space, by Bryce's mapping modes
//! (`docs/formats/texture.md`, "Mapping scale"). Shared by the viewport's baked textures and
//! the ray tracer.

use glam::Vec3;
use vybe_core::scene::DEFAULT_OBJECT_SCALE;

/// Texture-space units per unit of mapping space, before the texture's own scale, by Bryce's
/// mapping mode. Measured by matching the pattern size of every exactly reproduced texture in
/// the CD's material previews (a unit sphere); the medians per mode, rounded.
pub mod mapping_scale {
    /// Object Space and the modes vybe3d draws like it: per unit of the object's normalised
    /// coordinates (−1..1 across its widest side).
    pub const OBJECT: f64 = 0.33;
    /// World Space and World Top: per unit of a default-sized object's half width, so the
    /// pattern keeps its size in the world whatever the object's size.
    pub const WORLD: f64 = 1.0;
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
    /// The space for Bryce `mapping` mode on an object with these object-space bounds and this
    /// scale (object to world).
    pub fn new(mapping: u32, (min, max): (Vec3, Vec3), object_scale: Vec3) -> Self {
        if is_world_mapping(mapping) {
            let s = object_scale.abs().max(Vec3::splat(1e-6));
            return Self {
                origin: Vec3::ZERO,
                units: s / DEFAULT_OBJECT_SCALE * mapping_scale::WORLD as f32,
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

/// The object-space bounding box of some points (a unit box around the origin if empty).
pub fn bounds(points: &[Vec3]) -> (Vec3, Vec3) {
    let mut it = points.iter().copied().filter(|p| p.is_finite());
    let Some(first) = it.next() else {
        return (Vec3::splat(-1.0), Vec3::splat(1.0));
    };
    it.fold((first, first), |(lo, hi), p| (lo.min(p), hi.max(p)))
}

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
        let space = MappingSpace::new(0, b, Vec3::splat(3.0));
        let p = texture_point(Vec3::new(10.0, 1.0, 0.0), &space, [2.0, 1.0, 0.0]);
        assert!((p[0] - 2.0 * mapping_scale::OBJECT).abs() < 1e-6);
        assert_eq!(&p[1..], &[0.0, 0.0], "centred; a zero scale counts as 1");
        // The same shape at another size (or object scale) gets the same pattern.
        let small = MappingSpace::new(0, (b.0 / 10.0, b.1 / 10.0), Vec3::ONE);
        let q = texture_point(Vec3::new(1.0, 0.1, 0.0), &small, [2.0, 1.0, 0.0]);
        assert!((q[0] - p[0]).abs() < 1e-6);
        // Parametric is drawn the same way at its own scale; unknown modes like Object Space.
        let par = MappingSpace::new(2, b, Vec3::ONE);
        assert!((par.units.x * 10.0 - mapping_scale::PARAMETRIC as f32).abs() < 1e-6);
        assert_eq!(MappingSpace::new(99, b, Vec3::ONE), space);
    }

    #[test]
    fn world_space_follows_the_objects_size() {
        let b = (Vec3::splat(-1.0), Vec3::splat(1.0));
        let default = MappingSpace::new(1, b, Vec3::splat(DEFAULT_OBJECT_SCALE));
        let p = texture_point(Vec3::X, &default, [1.0; 3]);
        assert!((p[0] - mapping_scale::WORLD).abs() < 1e-6, "{p:?}");
        // Twice the size: twice as many repeats across it. Stretching stretches the space too.
        let big = MappingSpace::new(4, b, Vec3::new(20.0, 10.0, 10.0));
        let q = texture_point(Vec3::new(1.0, 1.0, 0.0), &big, [1.0; 3]);
        assert!((q[0] - 2.0 * p[0]).abs() < 1e-6 && (q[1] - p[0]).abs() < 1e-6);
        assert_eq!(
            big.origin,
            Vec3::ZERO,
            "the object's own origin, not its box centre"
        );
    }
}
