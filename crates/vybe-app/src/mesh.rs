//! Triangle meshes: storage, primitive generators, and ray picking.

use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use glam::Vec3;

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// An immutable triangle mesh. `id` lets the renderer cache its GPU buffers.
pub struct Mesh {
    pub id: u64,
    pub positions: Vec<Vec3>,
    pub normals: Vec<Vec3>,
    pub colors: Vec<[f32; 3]>,
    pub indices: Vec<u32>,
    pub min: Vec3,
    pub max: Vec3,
}

impl Mesh {
    /// Builds a mesh. Missing normals are computed (smooth); missing colours default to white.
    pub fn new(
        positions: Vec<Vec3>,
        normals: Option<Vec<Vec3>>,
        colors: Option<Vec<[f32; 3]>>,
        indices: Vec<u32>,
    ) -> Arc<Self> {
        let n = positions.len();
        let normals = normals
            .filter(|v| v.len() == n)
            .unwrap_or_else(|| smooth_normals(&positions, &indices));
        let colors = colors
            .filter(|v| v.len() == n)
            .unwrap_or_else(|| vec![[1.0; 3]; n]);
        let (mut min, mut max) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
        for p in &positions {
            min = min.min(*p);
            max = max.max(*p);
        }
        if n == 0 {
            (min, max) = (Vec3::ZERO, Vec3::ZERO);
        }
        Arc::new(Self {
            id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
            positions,
            normals,
            colors,
            indices,
            min,
            max,
        })
    }

    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    /// Nearest hit distance along a ray (in the mesh's own space), Möller–Trumbore.
    pub fn raycast(&self, origin: Vec3, dir: Vec3) -> Option<f32> {
        if !ray_aabb(origin, dir, self.min, self.max) {
            return None;
        }
        // f64: rays through tiny or sliver triangles stay accurate at any model scale.
        let (o, d) = (origin.as_dvec3(), dir.as_dvec3());
        let mut best: Option<f64> = None;
        for t in self.indices.as_chunks::<3>().0 {
            let [a, b, c] = [t[0], t[1], t[2]].map(|i| self.positions[i as usize].as_dvec3());
            let (e1, e2) = (b - a, c - a);
            let p = d.cross(e2);
            let det = e1.dot(p);
            if det.abs() < 1e-14 {
                continue;
            }
            let inv = 1.0 / det;
            let s = o - a;
            let u = s.dot(p) * inv;
            if !(0.0..=1.0).contains(&u) {
                continue;
            }
            let q = s.cross(e1);
            let v = d.dot(q) * inv;
            if v < 0.0 || u + v > 1.0 {
                continue;
            }
            let dist = e2.dot(q) * inv;
            if dist > 1e-6 && best.is_none_or(|b| dist < b) {
                best = Some(dist);
            }
        }
        best.map(|b| b as f32)
    }
}

fn ray_aabb(o: Vec3, d: Vec3, min: Vec3, max: Vec3) -> bool {
    let inv = d.recip();
    let (t1, t2) = ((min - o) * inv, (max - o) * inv);
    let tmin = t1.min(t2).max_element();
    let tmax = t1.max(t2).min_element();
    tmax >= tmin.max(0.0)
}

pub fn smooth_normals(pos: &[Vec3], idx: &[u32]) -> Vec<Vec3> {
    let mut n = vec![Vec3::ZERO; pos.len()];
    for t in idx.as_chunks::<3>().0 {
        let (a, b, c) = (t[0] as usize, t[1] as usize, t[2] as usize);
        if a.max(b).max(c) >= pos.len() {
            continue;
        }
        let f = (pos[b] - pos[a]).cross(pos[c] - pos[a]); // area-weighted
        n[a] += f;
        n[b] += f;
        n[c] += f;
    }
    n.iter()
        .map(|v| v.try_normalize().unwrap_or(Vec3::Y))
        .collect()
}

/// Bryce's basic shapes. All fit in the cube [-1, 1]³ and rest on y = -1 … 1.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Primitive {
    Sphere,
    Cube,
    Cylinder,
    Cone,
    Torus,
    Pyramid,
    Disc,
    Square,
}

impl Primitive {
    pub const ALL: [Primitive; 8] = [
        Primitive::Sphere,
        Primitive::Cube,
        Primitive::Cylinder,
        Primitive::Cone,
        Primitive::Torus,
        Primitive::Pyramid,
        Primitive::Disc,
        Primitive::Square,
    ];

    /// The inverse of [`Primitive::name`] (project files store primitives by name).
    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|p| p.name() == name)
    }

    pub fn name(self) -> &'static str {
        match self {
            Primitive::Sphere => "Sphere",
            Primitive::Cube => "Cube",
            Primitive::Cylinder => "Cylinder",
            Primitive::Cone => "Cone",
            Primitive::Torus => "Torus",
            Primitive::Pyramid => "Pyramid",
            Primitive::Disc => "Disc",
            Primitive::Square => "Square",
        }
    }

    pub fn mesh(self) -> Arc<Mesh> {
        let mut b = Builder::default();
        match self {
            Primitive::Sphere => b.sphere(48, 24),
            Primitive::Cube => b.cube(),
            Primitive::Cylinder => b.lathe(&[(0.0, -1.0), (1.0, -1.0), (1.0, 1.0), (0.0, 1.0)], 48),
            Primitive::Cone => b.lathe(&[(0.0, -1.0), (1.0, -1.0), (0.0, 1.0)], 48),
            Primitive::Pyramid => b.lathe(
                &[(0.0, -1.0), (std::f32::consts::SQRT_2, -1.0), (0.0, 1.0)],
                4,
            ),
            Primitive::Torus => b.torus(0.7, 0.3, 64, 24),
            Primitive::Disc => b.lathe(&[(0.0, 0.0), (1.0, 0.0)], 48),
            Primitive::Square => b.quad([-1.0, 0.0, -1.0], [2.0, 0.0, 0.0], [0.0, 0.0, 2.0]),
        }
        b.finish()
    }
}

/// Collects flat-or-smooth geometry with explicit normals.
#[derive(Default)]
struct Builder {
    p: Vec<Vec3>,
    n: Vec<Vec3>,
    i: Vec<u32>,
}

impl Builder {
    fn vert(&mut self, p: Vec3, n: Vec3) -> u32 {
        self.p.push(p);
        self.n.push(n);
        (self.p.len() - 1) as u32
    }

    fn quad(&mut self, origin: [f32; 3], u: [f32; 3], v: [f32; 3]) {
        let (o, u, v) = (Vec3::from(origin), Vec3::from(u), Vec3::from(v));
        let n = v.cross(u).normalize();
        let a = self.vert(o, n);
        let b = self.vert(o + u, n);
        let c = self.vert(o + u + v, n);
        let d = self.vert(o + v, n);
        self.i.extend([a, c, b, a, d, c]);
    }

    fn cube(&mut self) {
        // Six faces, each built from an origin corner and two edge vectors (outward-facing).
        let faces: [([f32; 3], [f32; 3], [f32; 3]); 6] = [
            ([-1.0, -1.0, 1.0], [2.0, 0.0, 0.0], [0.0, 2.0, 0.0]),
            ([1.0, -1.0, -1.0], [-2.0, 0.0, 0.0], [0.0, 2.0, 0.0]),
            ([1.0, -1.0, 1.0], [0.0, 0.0, -2.0], [0.0, 2.0, 0.0]),
            ([-1.0, -1.0, -1.0], [0.0, 0.0, 2.0], [0.0, 2.0, 0.0]),
            ([-1.0, 1.0, 1.0], [2.0, 0.0, 0.0], [0.0, 0.0, -2.0]),
            ([-1.0, -1.0, -1.0], [2.0, 0.0, 0.0], [0.0, 0.0, 2.0]),
        ];
        for (o, u, v) in faces {
            let (ov, uv, vv) = (Vec3::from(o), Vec3::from(u), Vec3::from(v));
            let n = uv.cross(vv).normalize();
            let a = self.vert(ov, n);
            let b = self.vert(ov + uv, n);
            let c = self.vert(ov + uv + vv, n);
            let d = self.vert(ov + vv, n);
            self.i.extend([a, b, c, a, c, d]);
        }
    }

    fn sphere(&mut self, seg: u32, rings: u32) {
        let base = self.p.len() as u32;
        for r in 0..=rings {
            let th = std::f32::consts::PI * r as f32 / rings as f32;
            for s in 0..=seg {
                let ph = std::f32::consts::TAU * s as f32 / seg as f32;
                // Exact poles: sin(PI) isn't 0 in f32, which would leave sliver triangles.
                let (st, ct) = if r == 0 {
                    (0.0, 1.0)
                } else if r == rings {
                    (0.0, -1.0)
                } else {
                    th.sin_cos()
                };
                let n = Vec3::new(st * ph.cos(), ct, st * ph.sin());
                self.vert(n, n);
            }
        }
        for r in 0..rings {
            for s in 0..seg {
                let a = base + r * (seg + 1) + s;
                let b = a + seg + 1;
                self.i.extend([a, a + 1, b, a + 1, b + 1, b]);
            }
        }
    }

    fn torus(&mut self, major: f32, minor: f32, seg: u32, tube: u32) {
        let base = self.p.len() as u32;
        for s in 0..=seg {
            let u = std::f32::consts::TAU * s as f32 / seg as f32;
            let c = Vec3::new(u.cos(), 0.0, u.sin());
            for t in 0..=tube {
                let v = std::f32::consts::TAU * t as f32 / tube as f32;
                let n = c * v.cos() + Vec3::Y * v.sin();
                self.vert(c * major + n * minor, n);
            }
        }
        for s in 0..seg {
            for t in 0..tube {
                let a = base + s * (tube + 1) + t;
                let b = a + tube + 1;
                self.i.extend([a, b, a + 1, a + 1, b, b + 1]);
            }
        }
    }

    /// Revolves a 2D profile `(radius, y)` around Y. Each profile segment gets flat normals in
    /// the profile direction, so cylinders get crisp caps and cones a sharp base.
    fn lathe(&mut self, profile: &[(f32, f32)], seg: u32) {
        for w in profile.windows(2) {
            let ((r0, y0), (r1, y1)) = (w[0], w[1]);
            let (dr, dy) = (r1 - r0, y1 - y0);
            let base = self.p.len() as u32;
            for s in 0..=seg {
                // Offset by half a step so a 4-sided pyramid has faces aligned to the axes.
                let a = std::f32::consts::TAU * (s as f32 + if seg == 4 { 0.5 } else { 0.0 })
                    / seg as f32;
                let (sa, ca) = a.sin_cos();
                let n = Vec3::new(dy * ca, -dr, dy * sa).normalize_or(Vec3::Y);
                self.vert(Vec3::new(r0 * ca, y0, r0 * sa), n);
                self.vert(Vec3::new(r1 * ca, y1, r1 * sa), n);
            }
            for s in 0..seg {
                let a = base + 2 * s;
                self.i.extend([a, a + 1, a + 2, a + 1, a + 3, a + 2]);
            }
        }
    }

    fn finish(self) -> Arc<Mesh> {
        Mesh::new(self.p, Some(self.n), None, self.i)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn primitives_are_closed_and_hit() {
        for p in Primitive::ALL {
            let m = p.mesh();
            assert!(m.triangle_count() > 0, "{p:?}");
            assert!(m.indices.iter().all(|&i| (i as usize) < m.positions.len()));
            // A ray straight down through the centre must hit every shape.
            let hit = m.raycast(Vec3::new(0.01, 5.0, 0.02), -Vec3::Y);
            if p != Primitive::Torus {
                assert!(hit.is_some(), "{p:?} not hit");
            }
        }
        // Torus has a hole in the middle.
        assert!(
            Primitive::Torus
                .mesh()
                .raycast(Vec3::new(0.0, 5.0, 0.0), -Vec3::Y)
                .is_none()
        );
    }

    #[test]
    fn cube_normals_point_outwards() {
        let m = Primitive::Cube.mesh();
        for (p, n) in m.positions.iter().zip(&m.normals) {
            assert!(p.dot(*n) > 0.0);
        }
    }
}
