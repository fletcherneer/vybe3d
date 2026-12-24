//! Infinite planes, as Bryce has them: flat, level sheets that run out to the horizon. A
//! ground plane to stand things on, a water plane to flood the low ground, and a cloud plane
//! high up, made to carry the Clouds & Fogs materials (see-through between the clouds).
//!
//! A plane only has a height: it can't be turned, sized or slid sideways. Renderers treat it
//! as truly infinite where they can (the ray tracer); the viewport draws a very large square.

use std::sync::{Arc, OnceLock};

use vybe_formats::Rgb;
use vybe_formats::material::{ColorChannel, Material, ValueChannel};

use crate::mesh::Mesh;
use crate::scene::DEFAULT_OBJECT_SCALE;

/// Half the side of the square the viewport draws for a plane, in world units: far enough that
/// its edge is lost in the haze from anywhere the camera can go.
pub const PLANE_HALF_SIZE: f32 = 50_000.0;

/// The kinds of infinite plane.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum PlaneKind {
    Ground,
    Water,
    Cloud,
}

impl PlaneKind {
    pub const ALL: [PlaneKind; 3] = [PlaneKind::Ground, PlaneKind::Water, PlaneKind::Cloud];

    pub fn name(self) -> &'static str {
        match self {
            PlaneKind::Ground => "Ground plane",
            PlaneKind::Water => "Water plane",
            PlaneKind::Cloud => "Cloud plane",
        }
    }

    /// The inverse of [`PlaneKind::name`] (project files store planes by name).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }

    /// What a click on its Library tile says it is for.
    pub fn description(self) -> &'static str {
        match self {
            PlaneKind::Ground => "An endless ground to stand things on",
            PlaneKind::Water => "An endless water surface, just above the ground",
            PlaneKind::Cloud => {
                "An endless layer of clouds high overhead: give it a Clouds & Fogs material"
            }
        }
    }

    /// Where a new plane goes, in world units above the ground.
    pub fn default_height(self) -> f32 {
        match self {
            PlaneKind::Ground => 0.0,
            // Just above the ground, so it floods the low parts of terrains.
            PlaneKind::Water => 0.1 * DEFAULT_OBJECT_SCALE,
            // Well above a default-sized object, below the camera's farthest zoom.
            PlaneKind::Cloud => 15.0 * DEFAULT_OBJECT_SCALE,
        }
    }

    /// The material a new plane starts with, when the library offers nothing better. Our own
    /// choices: the ground matches the default ground, the water is clear and reflective, the
    /// clouds are a thin white veil.
    pub fn default_material(self) -> Material {
        let color = |c: [f32; 3]| ColorChannel {
            color: Rgb(c),
            ..Default::default()
        };
        let value = |v: f32| ValueChannel {
            value: v,
            ..Default::default()
        };
        match self {
            // Lit by the sun and sky alone, like the default ground (no glow of its own).
            PlaneKind::Ground => Material {
                diffuse_color: color(GROUND_COLOR),
                ambience: value(0.0),
                ..Default::default()
            },
            PlaneKind::Water => Material {
                diffuse_color: color([0.1, 0.25, 0.35]),
                diffusion: value(0.3),
                specularity: value(0.8),
                reflection: value(0.35),
                transparency: value(0.5),
                transparent_color: color([0.6, 0.8, 0.85]),
                refraction: 1.33,
                ..Default::default()
            },
            PlaneKind::Cloud => Material {
                diffuse_color: color([1.0; 3]),
                ambient_color: color([1.0; 3]),
                ambience: value(0.3),
                specularity: value(0.0),
                transparency: value(0.6),
                ..Default::default()
            },
        }
    }
}

/// The colour of the ground when the scene has no ground plane of its own; a new ground plane
/// starts with it too.
pub const GROUND_COLOR: [f32; 3] = [0.55, 0.53, 0.5];

/// The square every plane is drawn with in the viewport: [`PLANE_HALF_SIZE`] each way at
/// y = 0, facing up. Shared, so its GPU copy is made once.
pub fn plane_mesh() -> Arc<Mesh> {
    static MESH: OnceLock<Arc<Mesh>> = OnceLock::new();
    MESH.get_or_init(|| {
        let s = PLANE_HALF_SIZE;
        Mesh::new(
            vec![
                glam::Vec3::new(-s, 0.0, -s),
                glam::Vec3::new(s, 0.0, -s),
                glam::Vec3::new(s, 0.0, s),
                glam::Vec3::new(-s, 0.0, s),
            ],
            Some(vec![glam::Vec3::Y; 4]),
            None,
            vec![0, 2, 1, 0, 3, 2],
        )
    })
    .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use glam::Vec3;

    #[test]
    fn names_round_trip() {
        for k in PlaneKind::ALL {
            assert_eq!(PlaneKind::from_name(k.name()), Some(k));
        }
        assert_eq!(PlaneKind::from_name("Sky plane"), None);
    }

    #[test]
    fn planes_start_in_their_places() {
        assert_eq!(PlaneKind::Ground.default_height(), 0.0);
        let water = PlaneKind::Water.default_height();
        let cloud = PlaneKind::Cloud.default_height();
        assert!(water > 0.0 && water < DEFAULT_OBJECT_SCALE, "{water}");
        assert!(cloud > 10.0 * DEFAULT_OBJECT_SCALE, "{cloud}");
        // Water lets light through and bends it; clouds are partly see-through.
        let w = PlaneKind::Water.default_material();
        assert!(w.transparency.value > 0.0 && w.refraction > 1.0);
        assert!(PlaneKind::Cloud.default_material().transparency.value > 0.0);
        assert_eq!(
            PlaneKind::Ground.default_material().diffuse_color.color.0,
            GROUND_COLOR
        );
    }

    #[test]
    fn the_plane_mesh_faces_up_and_is_shared() {
        let m = plane_mesh();
        assert!(Arc::ptr_eq(&m, &plane_mesh()));
        assert_eq!(m.triangle_count(), 2);
        assert_eq!(m.max.x, PLANE_HALF_SIZE);
        assert_eq!((m.min.y, m.max.y), (0.0, 0.0));
        // Hit from above, at the middle, and far out towards the edge.
        assert_eq!(m.raycast(Vec3::new(0.0, 5.0, 0.0), -Vec3::Y), Some(5.0));
        let far = PLANE_HALF_SIZE * 0.9;
        assert_eq!(m.raycast(Vec3::new(far, 2.0, -far), -Vec3::Y), Some(2.0));
        // Both triangles face up (counter-clockwise seen from above).
        for t in m.indices.as_chunks::<3>().0 {
            let [a, b, c] = t.map(|i| m.positions[i as usize]);
            assert!((b - a).cross(c - a).y > 0.0, "{t:?}");
        }
    }
}
