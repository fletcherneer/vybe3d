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

/// Lifts colours darker than a mid-dark grey up to it, keeping their hue: black models would
/// otherwise vanish against the Library's dark tiles. Brighter colours pass through unchanged.
fn legible(c: Vec3) -> Vec3 {
    const FLOOR: f32 = 0.4;
    let lum = c.dot(Vec3::new(0.2126, 0.7152, 0.0722));
    if lum >= FLOOR {
        c
    } else {
        c + Vec3::splat(FLOOR - lum)
    }
}

/// How far the thumbnail camera looks down, in degrees: a three-quarter view for objects.
pub const OBJECT_TILT: f32 = 25.0;

/// How a thumbnail is lit and framed: a studio setup with a key light from the upper left and
/// a weaker fill from the right, so every shape reads as solid against a dark tile.
mod studio {
    use glam::Vec3;

    /// The widest part of the object spans this fraction of the picture, from the centre.
    pub const FILL: f32 = 0.44;
    /// Directions towards the lights, in view space (x right, y up, z towards the viewer).
    pub const KEY: Vec3 = Vec3::new(-0.4, 0.8, 0.6);
    pub const FILL_LIGHT: Vec3 = Vec3::new(0.7, -0.1, 0.4);
    pub const AMBIENT: f32 = 0.22;
    pub const KEY_STRENGTH: f32 = 0.68;
    pub const FILL_STRENGTH: f32 = 0.25;
}

/// The thumbnail camera: turn 35° around Y, then tilt `tilt` degrees down; it looks down -Z.
fn thumbnail_view(tilt: f32) -> glam::Mat3 {
    glam::Mat3::from_rotation_x(tilt.to_radians())
        * glam::Mat3::from_rotation_y(-35f32.to_radians())
}

/// Renders the mesh into a `size`×`size` RGBA image (transparent background) for UI thumbnails:
/// a three-quarter view from above, orthographic, z-buffered, with soft two-light shading. The
/// mesh is centred and scaled to fit, so any shape fills the frame the same way. Vertex colours
/// are multiplied by `tint`.
pub fn thumbnail(mesh: &Mesh, size: usize, tint: [f32; 3]) -> Vec<[u8; 4]> {
    thumbnail_tilted(mesh, size, tint, OBJECT_TILT)
}

/// [`thumbnail`] seen from `tilt` degrees above the horizon (90 = straight down).
pub fn thumbnail_tilted(mesh: &Mesh, size: usize, tint: [f32; 3], tilt: f32) -> Vec<[u8; 4]> {
    let mut px = vec![[0u8; 4]; size * size];
    if size == 0 || mesh.positions.is_empty() {
        return px;
    }
    let rot = thumbnail_view(tilt);
    let centre = (mesh.min + mesh.max) * 0.5;
    let view: Vec<Vec3> = mesh.positions.iter().map(|p| rot * (*p - centre)).collect();
    let extent = view
        .iter()
        .fold(0f32, |m, p| m.max(p.x.abs()).max(p.y.abs()))
        .max(1e-6);
    let scale = size as f32 * studio::FILL / extent;
    let half = size as f32 * 0.5;
    let screen: Vec<Vec3> = view
        .iter()
        .map(|p| Vec3::new(half + p.x * scale, half - p.y * scale, p.z))
        .collect();
    let key = studio::KEY.normalize();
    let fill = studio::FILL_LIGHT.normalize();
    let mut depth = vec![f32::MIN; size * size];
    for t in mesh.indices.as_chunks::<3>().0 {
        let idx = [t[0], t[1], t[2]].map(|i| i as usize);
        if idx.iter().any(|&i| i >= screen.len()) {
            continue;
        }
        let [a, b, c] = idx.map(|i| screen[i]);
        let area = (b.x - a.x) * (c.y - a.y) - (b.y - a.y) * (c.x - a.x);
        if area.abs() < 1e-9 {
            continue;
        }
        let x0 = a.x.min(b.x).min(c.x).floor().max(0.0) as usize;
        let y0 = a.y.min(b.y).min(c.y).floor().max(0.0) as usize;
        let x1 = (a.x.max(b.x).max(c.x).ceil() as usize).min(size - 1);
        let y1 = (a.y.max(b.y).max(c.y).ceil() as usize).min(size - 1);
        let [na, nb, nc] = idx.map(|i| rot * mesh.normals.get(i).copied().unwrap_or(Vec3::Y));
        let [ca, cb, cc] = idx.map(|i| Vec3::from(mesh.colors.get(i).copied().unwrap_or([1.0; 3])));
        for y in y0..=y1 {
            for x in x0..=x1 {
                let (sx, sy) = (x as f32 + 0.5, y as f32 + 0.5);
                let w0 = ((b.x - sx) * (c.y - sy) - (b.y - sy) * (c.x - sx)) / area;
                let w1 = ((c.x - sx) * (a.y - sy) - (c.y - sy) * (a.x - sx)) / area;
                let w2 = 1.0 - w0 - w1;
                if w0 < 0.0 || w1 < 0.0 || w2 < 0.0 {
                    continue;
                }
                let z = w0 * a.z + w1 * b.z + w2 * c.z;
                let i = y * size + x;
                if z <= depth[i] {
                    continue;
                }
                depth[i] = z;
                // Two-sided: flat shapes (disc, square) seen from below still shade.
                let mut n = (na * w0 + nb * w1 + nc * w2).normalize_or(Vec3::Z);
                if n.z < 0.0 {
                    n = -n;
                }
                let l = studio::AMBIENT
                    + studio::KEY_STRENGTH * n.dot(key).max(0.0)
                    + studio::FILL_STRENGTH * n.dot(fill).max(0.0);
                let col = legible(ca * w0 + cb * w1 + cc * w2) * Vec3::from(tint) * l;
                let rgb = col
                    .to_array()
                    .map(|c| (c.clamp(0.0, 1.0) * 255.0).round() as u8);
                px[i] = [rgb[0], rgb[1], rgb[2], 255];
            }
        }
    }
    px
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
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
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

/// A torus around the y axis with the given ring (centre of the tube) and tube radii, as the
/// torus primitive is built.
pub fn torus(ring: f32, tube: f32) -> Arc<Mesh> {
    let mut b = Builder::default();
    b.torus(ring, tube, 64, 24);
    b.finish()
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
                self.i.extend([a, a + 1, b, a + 1, b + 1, b]);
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
    fn thumbnails_draw_each_shape_centred() {
        let n = 48;
        for p in Primitive::ALL {
            let img = thumbnail(&p.mesh(), n, [1.0; 3]);
            assert_eq!(img.len(), n * n);
            let lit: Vec<usize> = (0..n * n).filter(|&i| img[i][3] == 255).collect();
            // Every shape covers a fair part of the frame and leaves the corners empty.
            assert!(lit.len() > n * n / 10, "{p:?} covers only {}", lit.len());
            for c in [0, n - 1, n * (n - 1), n * n - 1] {
                assert_eq!(img[c][3], 0, "{p:?} corner {c}");
            }
            // Roughly centred: the mean lit pixel sits near the middle.
            let (sx, sy) = lit.iter().fold((0, 0), |(x, y), &i| (x + i % n, y + i / n));
            let (mx, my) = (sx / lit.len(), sy / lit.len());
            assert!(
                mx.abs_diff(n / 2) < n / 6 && my.abs_diff(n / 2) < n / 6,
                "{p:?}"
            );
            // Solids are shaded, not a flat silhouette (planar shapes have one tone).
            let greys: std::collections::BTreeSet<u8> = lit.iter().map(|&i| img[i][0]).collect();
            let planar = matches!(p, Primitive::Disc | Primitive::Square);
            assert!(planar || greys.len() > 1, "{p:?} is flat");
        }
    }

    #[test]
    fn thumbnail_keeps_the_nearer_surface() {
        // Two overlapping triangles, given in view space: the near one faces the key light
        // (bright), the far one faces away from it (dark). Whatever order they are drawn in,
        // the near one must show.
        let inv = thumbnail_view(OBJECT_TILT).transpose();
        let tri =
            |z: f32| [(-1.0, -1.0), (1.0, -1.0), (0.0, 1.0)].map(|(x, y)| inv * Vec3::new(x, y, z));
        let lit = inv * Vec3::new(-0.4, 0.8, 0.6).normalize();
        let unlit = inv * Vec3::new(0.6, -0.8, 0.05).normalize();
        let (near, far) = ((tri(0.5), lit), (tri(-0.5), unlit));
        let mut shades = Vec::new();
        for order in [[near, far], [far, near]] {
            let pos: Vec<Vec3> = order.iter().flat_map(|(t, _)| *t).collect();
            let nrm: Vec<Vec3> = order.iter().flat_map(|(_, n)| [*n; 3]).collect();
            let m = Mesh::new(pos, Some(nrm), None, (0..6).collect());
            let px = thumbnail(&m, 32, [1.0; 3])[16 * 32 + 16];
            assert_eq!(px[3], 255);
            shades.push(px[0]);
        }
        assert_eq!(shades[0], shades[1], "draw order changed the result");
        assert!(
            shades[0] > 200,
            "the far, darker triangle showed: {}",
            shades[0]
        );
    }

    #[test]
    fn thumbnail_uses_vertex_colours() {
        let cube = Primitive::Cube.mesh();
        let painted = |c: [f32; 3]| {
            let (p, n, i) = (
                cube.positions.clone(),
                cube.normals.clone(),
                cube.indices.clone(),
            );
            Mesh::new(p, Some(n), Some(vec![c; 24]), i)
        };
        let orange = painted([1.0, 0.5, 0.0]);
        let img = thumbnail(&orange, 32, [1.0; 3]);
        let px = img[16 * 32 + 16];
        assert_eq!(px[3], 255);
        assert!(px[0] > px[1] && px[1] > 30 && px[2] == 0, "{px:?}");
        // The tint multiplies in.
        let px = thumbnail(&orange, 32, [0.5, 1.0, 1.0])[16 * 32 + 16];
        assert!(px[0] < img[16 * 32 + 16][0], "{px:?}");
        // Black is lifted to a visible grey: its lit faces stand out from the dark tiles.
        let black = thumbnail(&painted([0.0; 3]), 32, [1.0; 3]);
        let brightest = black.iter().filter(|p| p[3] == 255).map(|p| p[0]).max();
        assert!(brightest > Some(70), "{brightest:?}");
        assert!(black.iter().all(|p| p[0] == p[1] && p[1] == p[2]));
    }

    #[test]
    fn legible_lifts_only_dark_colours() {
        assert_eq!(legible(Vec3::ONE), Vec3::ONE);
        assert_eq!(legible(Vec3::new(1.0, 0.5, 0.0)), Vec3::new(1.0, 0.5, 0.0));
        assert!((legible(Vec3::ZERO) - Vec3::splat(0.4)).length() < 1e-6);
        // A dark blue keeps its hue: still bluest.
        let b = legible(Vec3::new(0.0, 0.0, 0.5));
        assert!(b.z > b.x && b.x == b.y);
    }

    #[test]
    fn thumbnail_handles_degenerate_input() {
        assert!(thumbnail(&Primitive::Cube.mesh(), 0, [1.0; 3]).is_empty());
        let empty = Mesh::new(vec![], None, None, vec![]);
        assert!(thumbnail(&empty, 8, [1.0; 3]).iter().all(|p| p[3] == 0));
        // Out-of-range indices are skipped, not a panic.
        let bad = Mesh::new(
            vec![Vec3::ZERO, Vec3::X, Vec3::Y],
            None,
            None,
            vec![0, 1, 7],
        );
        assert!(thumbnail(&bad, 8, [1.0; 3]).iter().all(|p| p[3] == 0));
    }

    #[test]
    fn cube_normals_point_outwards() {
        let m = Primitive::Cube.mesh();
        for (p, n) in m.positions.iter().zip(&m.normals) {
            assert!(p.dot(*n) > 0.0);
        }
    }

    #[test]
    fn every_primitive_is_wound_to_face_outwards() {
        for p in Primitive::ALL {
            let m = p.mesh();
            for t in m.indices.as_chunks::<3>().0.iter() {
                let [a, b, c] = [0, 1, 2].map(|i| m.positions[t[i] as usize]);
                let face = (b - a).cross(c - a);
                if face.length() < 1e-6 {
                    continue;
                }
                let normal: Vec3 = t.iter().map(|&i| m.normals[i as usize]).sum();
                assert!(face.dot(normal) > 0.0, "{p:?}");
            }
        }
    }
}
