//! A bounding volume hierarchy over world-space triangles and spheres, for finding what a ray
//! hits.

use glam::{Affine3A, Mat3, Vec3};

/// How far outside a triangle, in barycentric terms, still counts as on it: rounding can
/// otherwise let a ray slip between two triangles along the edge they share.
const EDGE: f32 = 1e-6;

/// A triangle in world space, stored as a corner and two edges (what the hit test needs).
#[derive(Debug, Clone, Copy)]
pub struct Triangle {
    pub v0: Vec3,
    pub e1: Vec3,
    pub e2: Vec3,
}

impl Triangle {
    pub fn new(a: Vec3, b: Vec3, c: Vec3) -> Self {
        Self {
            v0: a,
            e1: b - a,
            e2: c - a,
        }
    }

    fn bounds(&self) -> (Vec3, Vec3) {
        let (b, c) = (self.v0 + self.e1, self.v0 + self.e2);
        let (lo, hi) = (self.v0.min(b).min(c), self.v0.max(b).max(c));
        // Room for the hits [`EDGE`] allows just outside the triangle.
        let pad = Vec3::splat((hi - lo).max_element() * 2.0 * EDGE);
        (lo - pad, hi + pad)
    }

    /// Distance along the ray and the barycentric (u, v) of the hit, if any (Möller–Trumbore).
    /// Both faces count.
    fn hit(&self, origin: Vec3, dir: Vec3, t_max: f32) -> Option<(f32, f32, f32)> {
        let p = dir.cross(self.e2);
        let det = self.e1.dot(p);
        if det.abs() < 1e-12 {
            return None;
        }
        let inv = 1.0 / det;
        let s = origin - self.v0;
        let u = s.dot(p) * inv;
        if !(-EDGE..=1.0 + EDGE).contains(&u) {
            return None;
        }
        let q = s.cross(self.e1);
        let v = dir.dot(q) * inv;
        if v < -EDGE || u + v > 1.0 + EDGE {
            return None;
        }
        let t = self.e2.dot(q) * inv;
        (t > 0.0 && t < t_max).then_some((t, u, v))
    }
}

/// An exact ball, squashed, sheared and turned as its object is: the unit sphere of the
/// object's space. Bryce's spheres aren't facets, and fine textures show the difference.
#[derive(Debug, Clone, Copy)]
pub struct Sphere {
    to_unit: Affine3A,
    min: Vec3,
    max: Vec3,
}

impl Sphere {
    /// The unit sphere placed in the world by `place`, which must be invertible.
    pub fn new(place: Affine3A) -> Self {
        // An ellipsoid reaches as far along each axis as that row of its matrix is long.
        let rows = Mat3::from(place.matrix3).transpose();
        let half = Vec3::new(
            rows.x_axis.length(),
            rows.y_axis.length(),
            rows.z_axis.length(),
        );
        let centre = Vec3::from(place.translation);
        Self {
            to_unit: place.inverse(),
            min: centre - half,
            max: centre + half,
        }
    }

    /// Distance along the ray to the nearer crossing ahead of it, if within `t_max`.
    fn hit(&self, origin: Vec3, dir: Vec3, t_max: f32) -> Option<f32> {
        let o = self.to_unit.transform_point3(origin);
        let d = self.to_unit.transform_vector3(dir);
        let a = d.length_squared();
        // b² - ac written so that it doesn't cancel for a small ball far away.
        let disc = a - o.cross(d).length_squared();
        if a <= 0.0 || disc < 0.0 {
            return None;
        }
        let (mid, half) = (-o.dot(d) / a, disc.sqrt() / a);
        [mid - half, mid + half]
            .into_iter()
            .find(|t| *t > 0.0)
            .filter(|t| *t < t_max)
    }
}

/// Something a ray can hit.
#[derive(Debug, Clone, Copy)]
pub enum Shape {
    Triangle(Triangle),
    Sphere(Sphere),
}

impl From<Triangle> for Shape {
    fn from(t: Triangle) -> Self {
        Self::Triangle(t)
    }
}

impl Shape {
    fn bounds(&self) -> (Vec3, Vec3) {
        match self {
            Self::Triangle(t) => t.bounds(),
            Self::Sphere(s) => (s.min, s.max),
        }
    }

    /// Distance and, on a triangle, the barycentric (u, v) of the hit.
    fn hit(&self, origin: Vec3, dir: Vec3, t_max: f32) -> Option<(f32, f32, f32)> {
        match self {
            Self::Triangle(t) => t.hit(origin, dir, t_max),
            Self::Sphere(s) => s.hit(origin, dir, t_max).map(|t| (t, 0.0, 0.0)),
        }
    }
}

/// Where a ray met a shape.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Hit {
    pub t: f32,
    /// Index of the shape, as passed to [`Bvh::build`].
    pub triangle: u32,
    pub u: f32,
    pub v: f32,
}

#[derive(Debug, Clone, Copy)]
struct Node {
    min: Vec3,
    max: Vec3,
    /// Leaf: first entry in `order`; inner node: index of the left child (the right follows it).
    first: u32,
    /// Shapes in a leaf, 0 for an inner node.
    count: u32,
}

/// Shapes per leaf, at most.
const LEAF_SIZE: usize = 4;

pub struct Bvh {
    shapes: Vec<Shape>,
    nodes: Vec<Node>,
    order: Vec<u32>,
}

impl Bvh {
    pub fn build<S: Into<Shape>>(shapes: impl IntoIterator<Item = S>) -> Self {
        let shapes: Vec<Shape> = shapes.into_iter().map(Into::into).collect();
        let bounds: Vec<(Vec3, Vec3)> = shapes.iter().map(Shape::bounds).collect();
        let centres: Vec<Vec3> = bounds.iter().map(|(a, b)| (*a + *b) * 0.5).collect();
        let mut order: Vec<u32> = (0..shapes.len() as u32).collect();
        let mut nodes = Vec::with_capacity(shapes.len() * 2 / LEAF_SIZE + 1);
        nodes.push(Node {
            min: Vec3::ZERO,
            max: Vec3::ZERO,
            first: 0,
            count: 0,
        });
        // Work list of (node, start, end) ranges in `order`.
        let mut stack = vec![(0usize, 0usize, order.len())];
        while let Some((node, start, end)) = stack.pop() {
            let range = &mut order[start..end];
            let (mut lo, mut hi) = (Vec3::splat(f32::MAX), Vec3::splat(f32::MIN));
            let (mut clo, mut chi) = (lo, hi);
            for &i in range.iter() {
                let (a, b) = bounds[i as usize];
                lo = lo.min(a);
                hi = hi.max(b);
                clo = clo.min(centres[i as usize]);
                chi = chi.max(centres[i as usize]);
            }
            nodes[node].min = lo;
            nodes[node].max = hi;
            let extent = chi - clo;
            let axis = if extent.x >= extent.y && extent.x >= extent.z {
                0
            } else if extent.y >= extent.z {
                1
            } else {
                2
            };
            if range.len() <= LEAF_SIZE || extent[axis] <= 0.0 {
                nodes[node].first = start as u32;
                nodes[node].count = range.len() as u32;
                continue;
            }
            // Split at the median centre along the widest axis.
            let mid = range.len() / 2;
            range.select_nth_unstable_by(mid, |a, b| {
                centres[*a as usize][axis].total_cmp(&centres[*b as usize][axis])
            });
            let left = nodes.len();
            for _ in 0..2 {
                nodes.push(Node {
                    min: Vec3::ZERO,
                    max: Vec3::ZERO,
                    first: 0,
                    count: 0,
                });
            }
            nodes[node].first = left as u32;
            stack.push((left, start, start + mid));
            stack.push((left + 1, start + mid, end));
        }
        Self {
            shapes,
            nodes,
            order,
        }
    }

    pub fn is_empty(&self) -> bool {
        self.shapes.is_empty()
    }

    /// The nearest shape the ray hits closer than `t_max`.
    pub fn intersect(&self, origin: Vec3, dir: Vec3, t_max: f32) -> Option<Hit> {
        if self.shapes.is_empty() {
            return None;
        }
        let inv = dir.recip();
        let mut best: Option<Hit> = None;
        let mut limit = t_max;
        let mut stack = [0u32; 64];
        let mut top = 1;
        while top > 0 {
            top -= 1;
            let node = &self.nodes[stack[top] as usize];
            if !slab(node.min, node.max, origin, inv, limit) {
                continue;
            }
            if node.count > 0 {
                let first = node.first as usize;
                for &i in &self.order[first..first + node.count as usize] {
                    if let Some((t, u, v)) = self.shapes[i as usize].hit(origin, dir, limit) {
                        limit = t;
                        best = Some(Hit {
                            t,
                            triangle: i,
                            u,
                            v,
                        });
                    }
                }
            } else if top + 2 <= stack.len() {
                stack[top] = node.first;
                stack[top + 1] = node.first + 1;
                top += 2;
            }
        }
        best
    }
}

/// Whether the ray enters the box before `t_max`.
fn slab(min: Vec3, max: Vec3, origin: Vec3, inv: Vec3, t_max: f32) -> bool {
    let a = (min - origin) * inv;
    let b = (max - origin) * inv;
    let near = a.min(b).max_element().max(0.0);
    let far = a.max(b).min_element().min(t_max);
    // NaN (a ray along a box face) compares false: treat it as a hit to stay safe.
    near <= far || near.is_nan() || far.is_nan()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(z: f32) -> [Triangle; 2] {
        let (a, b, c, d) = (
            Vec3::new(-1.0, -1.0, z),
            Vec3::new(1.0, -1.0, z),
            Vec3::new(1.0, 1.0, z),
            Vec3::new(-1.0, 1.0, z),
        );
        [Triangle::new(a, b, c), Triangle::new(a, c, d)]
    }

    #[test]
    fn rays_find_the_nearest_triangle() {
        let mut tris = Vec::new();
        for z in [5.0, 2.0, 9.0] {
            tris.extend(quad(z));
        }
        let bvh = Bvh::build(tris);
        let hit = bvh.intersect(Vec3::ZERO, Vec3::Z, f32::MAX).unwrap();
        assert!((hit.t - 2.0).abs() < 1e-5);
        assert!(hit.triangle == 2 || hit.triangle == 3);
        // Limited to under 2, nothing.
        assert!(bvh.intersect(Vec3::ZERO, Vec3::Z, 1.5).is_none());
        // Looking away, nothing.
        assert!(bvh.intersect(Vec3::ZERO, -Vec3::Z, f32::MAX).is_none());
        // Off to the side, nothing.
        assert!(
            bvh.intersect(Vec3::new(3.0, 0.0, 0.0), Vec3::Z, f32::MAX)
                .is_none()
        );
    }

    #[test]
    fn a_big_mesh_agrees_with_testing_every_triangle() {
        // A grid of small triangles at varying depths.
        let mut tris = Vec::new();
        for i in 0..40 {
            for j in 0..40 {
                let (x, y) = (i as f32 * 0.1 - 2.0, j as f32 * 0.1 - 2.0);
                let z = 3.0 + ((i * 7 + j * 13) % 11) as f32 * 0.1;
                tris.push(Triangle::new(
                    Vec3::new(x, y, z),
                    Vec3::new(x + 0.1, y, z),
                    Vec3::new(x, y + 0.1, z + 0.05),
                ));
            }
        }
        let bvh = Bvh::build(tris.clone());
        for k in 0..200 {
            let d = Vec3::new(
                (k % 20) as f32 * 0.03 - 0.3,
                (k / 20) as f32 * 0.06 - 0.3,
                1.0,
            )
            .normalize();
            let brute = tris
                .iter()
                .filter_map(|t| t.hit(Vec3::ZERO, d, f32::MAX))
                .map(|h| h.0)
                .fold(f32::MAX, f32::min);
            let got = bvh
                .intersect(Vec3::ZERO, d, f32::MAX)
                .map_or(f32::MAX, |h| h.t);
            assert_eq!(got, brute, "ray {k}");
        }
    }

    #[test]
    fn an_empty_tree_hits_nothing() {
        let bvh = Bvh::build(Vec::<Triangle>::new());
        assert!(bvh.is_empty());
        assert!(bvh.intersect(Vec3::ZERO, Vec3::Z, f32::MAX).is_none());
    }

    #[test]
    fn degenerate_triangles_are_harmless() {
        let p = Vec3::new(0.0, 0.0, 1.0);
        let bvh = Bvh::build(vec![Triangle::new(p, p, p); 10]);
        assert!(bvh.intersect(Vec3::ZERO, Vec3::Z, f32::MAX).is_none());
    }

    #[test]
    fn a_sphere_is_round_between_any_facets() {
        // A ball of radius 10 centred 50 down the z axis.
        let ball = Sphere::new(Affine3A::from_scale_rotation_translation(
            Vec3::splat(10.0),
            glam::Quat::IDENTITY,
            Vec3::new(0.0, 0.0, 50.0),
        ));
        let bvh = Bvh::build([Shape::Sphere(ball)]);
        for x in [0.0, 1.234, 7.77, 9.999] {
            let hit = bvh.intersect(Vec3::X * x, Vec3::Z, f32::MAX).unwrap();
            let expected = 50.0 - (100.0f32 - x * x).sqrt();
            assert!((hit.t - expected).abs() < 1e-3, "{x}: {}", hit.t);
        }
        assert!(bvh.intersect(Vec3::X * 10.001, Vec3::Z, f32::MAX).is_none());
        // From inside, the far side; behind the ray or past the limit, nothing.
        let inside = bvh.intersect(Vec3::Z * 50.0, Vec3::Z, f32::MAX).unwrap();
        assert!((inside.t - 10.0).abs() < 1e-4);
        assert!(bvh.intersect(Vec3::ZERO, -Vec3::Z, f32::MAX).is_none());
        assert!(bvh.intersect(Vec3::ZERO, Vec3::Z, 39.0).is_none());
    }

    #[test]
    fn a_squashed_and_turned_sphere_is_hit_and_bounded() {
        // Radii 4, 1, 2, then turned a quarter about y: 2 along x, 4 along z.
        let ball = Sphere::new(Affine3A::from_scale_rotation_translation(
            Vec3::new(4.0, 1.0, 2.0),
            glam::Quat::from_rotation_y(std::f32::consts::FRAC_PI_2),
            Vec3::ZERO,
        ));
        let (lo, hi) = (ball.min, ball.max);
        assert!(lo.distance(Vec3::new(-2.0, -1.0, -4.0)) < 1e-4, "{lo}");
        assert!(hi.distance(Vec3::new(2.0, 1.0, 4.0)) < 1e-4, "{hi}");
        let bvh = Bvh::build([Shape::Sphere(ball)]);
        let hit = |from: Vec3| bvh.intersect(from, -from.normalize(), f32::MAX).unwrap().t;
        assert!((hit(Vec3::X * 20.0) - 18.0).abs() < 1e-4);
        assert!((hit(Vec3::Z * 20.0) - 16.0).abs() < 1e-4);
    }
}
