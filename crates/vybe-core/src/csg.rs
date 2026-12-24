//! Boolean operations on closed triangle meshes, for Bryce's negative and intersecting objects.
//!
//! The classic BSP-tree method (Naylor, Amanatides and Thibault, 1990): each solid's faces make a
//! tree that splits space into inside and outside, and each solid's faces are clipped against the
//! other's tree. Walks use explicit stacks, since a convex solid's tree is as deep as it has faces.

use std::sync::Arc;

use glam::{DMat3, DMat4, DVec3, Mat4, Vec3};

use crate::mesh::Mesh;

/// How far from a plane still counts as on it, in the base mesh's units (primitives span ±1).
const EPSILON: f64 = 1e-5;

/// What a cutter does to the mesh it's applied to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    /// Takes the cutter's volume away.
    Subtract,
    /// Keeps only what's inside the cutter.
    Intersect,
}

/// Applies `cuts` in turn to `base`. Each cutter comes with the matrix taking it into the base's
/// space. Cutters that aren't solids (flat shapes) are ignored. `None` if nothing is left.
pub fn cut(base: &Mesh, cuts: &[(Op, Arc<Mesh>, Mat4)]) -> Option<Arc<Mesh>> {
    let mut solid = polygons(base, Mat4::IDENTITY);
    for (op, mesh, to_base) in cuts {
        if solid.is_empty() {
            break;
        }
        let flat = (mesh.max - mesh.min).min_element() <= 0.0;
        if flat || !to_base.is_finite() || to_base.determinant() == 0.0 {
            continue;
        }
        let cutter = polygons(mesh, *to_base);
        solid = if !overlap(&bounds(&solid), &bounds(&cutter)) {
            match op {
                Op::Subtract => solid,
                Op::Intersect => Vec::new(),
            }
        } else {
            combine(*op, solid, cutter)
        };
    }
    triangles(&solid)
}

#[derive(Clone, Copy)]
struct Vertex {
    position: DVec3,
    normal: DVec3,
}

#[derive(Clone, Copy)]
struct Plane {
    normal: DVec3,
    w: f64,
}

impl Plane {
    fn flipped(self) -> Self {
        Self {
            normal: -self.normal,
            w: -self.w,
        }
    }
}

#[derive(Clone)]
struct Polygon {
    vertices: Vec<Vertex>,
    plane: Plane,
}

impl Polygon {
    fn flip(&mut self) {
        self.vertices.reverse();
        self.vertices.iter_mut().for_each(|v| v.normal = -v.normal);
        self.plane = self.plane.flipped();
    }
}

fn polygons(mesh: &Mesh, matrix: Mat4) -> Vec<Polygon> {
    let m: DMat4 = matrix.as_dmat4();
    let normals = DMat3::from_mat4(m).inverse().transpose();
    let mirrored = m.determinant() < 0.0;
    mesh.indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter_map(|t| {
            let mut vertices: Vec<Vertex> = t
                .iter()
                .map(|&i| {
                    let i = i as usize;
                    Vertex {
                        position: m.transform_point3(mesh.positions[i].as_dvec3()),
                        normal: (normals * mesh.normals[i].as_dvec3()).normalize_or_zero(),
                    }
                })
                .collect();
            if mirrored {
                vertices.swap(1, 2);
            }
            let [a, b, c] = [0, 1, 2].map(|i| vertices[i].position);
            let normal = (b - a).cross(c - a).try_normalize()?;
            Some(Polygon {
                vertices,
                plane: Plane {
                    normal,
                    w: normal.dot(a),
                },
            })
        })
        .collect()
}

fn triangles(polygons: &[Polygon]) -> Option<Arc<Mesh>> {
    let (mut positions, mut normals, mut indices) = (Vec::new(), Vec::new(), Vec::new());
    for p in polygons {
        let first = positions.len() as u32;
        for v in &p.vertices {
            positions.push(v.position.as_vec3());
            normals.push(v.normal.as_vec3().normalize_or(Vec3::Y));
        }
        for i in 1..p.vertices.len() as u32 - 1 {
            let [a, b, c] = [0, i, i + 1].map(|k| positions[(first + k) as usize]);
            if (b - a).cross(c - a).length_squared() > 0.0 {
                indices.extend([first, first + i, first + i + 1]);
            }
        }
    }
    (!indices.is_empty()).then(|| Mesh::new(positions, Some(normals), None, indices))
}

type Bounds = (DVec3, DVec3);

fn bounds<'a>(polygons: impl IntoIterator<Item = &'a Polygon>) -> Bounds {
    polygons
        .into_iter()
        .flat_map(|p| &p.vertices)
        .fold((DVec3::INFINITY, DVec3::NEG_INFINITY), |(lo, hi), v| {
            (lo.min(v.position), hi.max(v.position))
        })
}

fn overlap((a0, a1): &Bounds, (b0, b1): &Bounds) -> bool {
    a0.cmple(*b1 + EPSILON).all() && b0.cmple(*a1 + EPSILON).all()
}

/// The polygons that reach into `area`, and those that can't touch anything in it.
fn split_by_reach(polygons: Vec<Polygon>, area: &Bounds) -> (Vec<Polygon>, Vec<Polygon>) {
    polygons
        .into_iter()
        .partition(|p| overlap(&bounds([p]), area))
}

/// The faces of `a` and `b` that bound the result. Faces are clipped as they were given, not as
/// the trees split them, so repeated cuts don't keep shattering the mesh.
///
/// [`Tree::clip`] keeps what's outside, counting a face that lies on the surface and faces the
/// same way as outside. Flipping the faces or turning the tree inside out changes which of the
/// two kinds of touching face survives, which is what picks one copy where `a` and `b` share
/// a plane.
fn combine(op: Op, a: Vec<Polygon>, b: Vec<Polygon>) -> Vec<Polygon> {
    let (a_bounds, b_bounds) = (bounds(&a), bounds(&b));
    let mut outside_a = Tree::new(a.clone());
    outside_a.invert();
    let mut tree_b = Tree::new(b.clone());
    if op == Op::Intersect {
        tree_b.invert();
    }
    // Of `a`: what's outside `b` (or inside it, to intersect).
    let (near, far) = split_by_reach(a, &b_bounds);
    let mut kept = flipped(tree_b.clip(flipped(near)));
    if op == Op::Subtract {
        kept.extend(far);
    }
    // Of `b`: what's strictly inside `a`, so shared faces come from `a` alone.
    let (b, _) = split_by_reach(b, &a_bounds);
    let inner = flipped(outside_a.clip(flipped(outside_a.clip(b))));
    kept.append(&mut if op == Op::Subtract {
        flipped(inner)
    } else {
        inner
    });
    kept
}

fn flipped(mut polygons: Vec<Polygon>) -> Vec<Polygon> {
    polygons.iter_mut().for_each(Polygon::flip);
    polygons
}

struct Node {
    plane: Plane,
    on: Vec<Polygon>,
    front: Option<usize>,
    back: Option<usize>,
}

/// A BSP tree; node 0 is the root.
#[derive(Default)]
struct Tree {
    nodes: Vec<Node>,
}

/// Where the pieces of a polygon fall relative to a plane.
#[derive(Default)]
struct Sides {
    on_front: Vec<Polygon>,
    on_back: Vec<Polygon>,
    front: Vec<Polygon>,
    back: Vec<Polygon>,
}

/// Puts `polygon` on its side of `plane`, cutting it in two if it straddles.
fn split(plane: Plane, polygon: Polygon, out: &mut Sides) {
    let side: Vec<i8> = polygon
        .vertices
        .iter()
        .map(|v| {
            let d = plane.normal.dot(v.position) - plane.w;
            if d > EPSILON {
                1
            } else if d < -EPSILON {
                -1
            } else {
                0
            }
        })
        .collect();
    match (side.contains(&1), side.contains(&-1)) {
        (false, false) => {
            if plane.normal.dot(polygon.plane.normal) > 0.0 {
                out.on_front.push(polygon);
            } else {
                out.on_back.push(polygon);
            }
        }
        (true, false) => out.front.push(polygon),
        (false, true) => out.back.push(polygon),
        (true, true) => {
            let (mut front, mut back) = (Vec::new(), Vec::new());
            let n = polygon.vertices.len();
            for i in 0..n {
                let j = (i + 1) % n;
                let (a, b) = (polygon.vertices[i], polygon.vertices[j]);
                if side[i] >= 0 {
                    front.push(a);
                }
                if side[i] <= 0 {
                    back.push(a);
                }
                if side[i] * side[j] < 0 {
                    let t = (plane.w - plane.normal.dot(a.position))
                        / plane.normal.dot(b.position - a.position);
                    let v = Vertex {
                        position: a.position.lerp(b.position, t),
                        normal: a.normal.lerp(b.normal, t),
                    };
                    front.push(v);
                    back.push(v);
                }
            }
            for (vertices, to) in [(front, &mut out.front), (back, &mut out.back)] {
                if vertices.len() >= 3 {
                    to.push(Polygon {
                        vertices,
                        plane: polygon.plane,
                    });
                }
            }
        }
    }
}

/// How many faces are tried as a node's plane.
const SPLITTER_CANDIDATES: usize = 8;

/// The plane of one of `polygons`, chosen to cut through few of the others: every cut leaves
/// more faces behind.
fn splitter(polygons: &[Polygon]) -> Option<Plane> {
    let step = (polygons.len() / SPLITTER_CANDIDATES).max(1);
    polygons
        .iter()
        .step_by(step)
        .map(|c| c.plane)
        .min_by_key(|plane| {
            polygons
                .iter()
                .step_by(step.div_ceil(4))
                .filter(|p| {
                    let d = |v: &Vertex| plane.normal.dot(v.position) - plane.w;
                    p.vertices.iter().any(|v| d(v) > EPSILON)
                        && p.vertices.iter().any(|v| d(v) < -EPSILON)
                })
                .count()
        })
}

impl Tree {
    fn new(polygons: Vec<Polygon>) -> Self {
        let mut t = Self::default();
        t.add(polygons);
        t
    }

    fn node(&mut self, plane: Plane) -> usize {
        self.nodes.push(Node {
            plane,
            on: Vec::new(),
            front: None,
            back: None,
        });
        self.nodes.len() - 1
    }

    fn add(&mut self, polygons: Vec<Polygon>) {
        let Some(first) = polygons.first() else {
            return;
        };
        if self.nodes.is_empty() {
            self.node(splitter(&polygons).unwrap_or(first.plane));
        }
        let mut work = vec![(0, polygons)];
        while let Some((i, polygons)) = work.pop() {
            let plane = self.nodes[i].plane;
            let mut s = Sides::default();
            polygons.into_iter().for_each(|p| split(plane, p, &mut s));
            self.nodes[i].on.append(&mut s.on_front);
            self.nodes[i].on.append(&mut s.on_back);
            for (list, is_front) in [(s.front, true), (s.back, false)] {
                let Some(plane) = splitter(&list) else {
                    continue;
                };
                let child = if is_front {
                    self.nodes[i].front
                } else {
                    self.nodes[i].back
                };
                let child = child.unwrap_or_else(|| {
                    let c = self.node(plane);
                    if is_front {
                        self.nodes[i].front = Some(c);
                    } else {
                        self.nodes[i].back = Some(c);
                    }
                    c
                });
                work.push((child, list));
            }
        }
    }

    /// Turns the solid inside out.
    fn invert(&mut self) {
        for n in &mut self.nodes {
            n.on.iter_mut().for_each(Polygon::flip);
            n.plane = n.plane.flipped();
            std::mem::swap(&mut n.front, &mut n.back);
        }
    }

    /// The parts of `polygons` outside this solid. One that loses nothing stays whole.
    fn clip(&self, polygons: Vec<Polygon>) -> Vec<Polygon> {
        if self.nodes.is_empty() {
            return polygons;
        }
        let mut out = Vec::new();
        for p in polygons {
            let (mut pieces, lost) = self.clip_one(p.clone());
            if lost {
                out.append(&mut pieces);
            } else {
                out.push(p);
            }
        }
        out
    }

    /// The pieces of `polygon` outside this solid, and whether any of it was inside.
    fn clip_one(&self, polygon: Polygon) -> (Vec<Polygon>, bool) {
        let mut kept = Vec::new();
        let mut lost = false;
        let mut work = vec![(0, vec![polygon])];
        while let Some((i, polygons)) = work.pop() {
            let node = &self.nodes[i];
            let mut s = Sides::default();
            polygons
                .into_iter()
                .for_each(|p| split(node.plane, p, &mut s));
            s.front.append(&mut s.on_front);
            s.back.append(&mut s.on_back);
            match node.front {
                Some(c) if !s.front.is_empty() => work.push((c, s.front)),
                _ => kept.append(&mut s.front),
            }
            // With nothing behind, what's there is inside the solid: dropped.
            match node.back {
                Some(c) if !s.back.is_empty() => work.push((c, s.back)),
                _ => lost |= !s.back.is_empty(),
            }
        }
        (kept, lost)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Primitive;

    fn volume(m: &Mesh) -> f32 {
        m.indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                let [a, b, c] = [0, 1, 2].map(|i| m.positions[t[i] as usize]);
                a.dot(b.cross(c)) / 6.0
            })
            .sum()
    }

    fn cube() -> Arc<Mesh> {
        Primitive::Cube.mesh()
    }

    #[test]
    fn a_hole_and_an_overlap_have_the_right_volumes() {
        let base = cube();
        let full = volume(&base);
        assert!((full - 8.0).abs() < 1e-3, "{full}");
        // A cube shifted halfway along x shares half of the base.
        let half = Mat4::from_translation(Vec3::X);
        let less = cut(&base, &[(Op::Subtract, cube(), half)]).unwrap();
        assert!((volume(&less) - 4.0).abs() < 1e-3, "{}", volume(&less));
        assert!(less.max.x.abs() < 1e-4);
        let both = cut(&base, &[(Op::Intersect, cube(), half)]).unwrap();
        assert!((volume(&both) - 4.0).abs() < 1e-3, "{}", volume(&both));
        assert!(both.min.x.abs() < 1e-4);
        // A bar right through leaves a square tube.
        let bar = Mat4::from_scale(Vec3::new(0.5, 3.0, 0.5));
        let tube = cut(&base, &[(Op::Subtract, cube(), bar)]).unwrap();
        assert!((volume(&tube) - 6.0).abs() < 1e-3, "{}", volume(&tube));
        // A mirrored cutter still cuts, rather than adding.
        let mirrored = Mat4::from_scale(Vec3::new(-0.5, 3.0, 0.5));
        let tube = cut(&base, &[(Op::Subtract, cube(), mirrored)]).unwrap();
        assert!((volume(&tube) - 6.0).abs() < 1e-3, "{}", volume(&tube));
    }

    #[test]
    fn missing_swallowing_and_flat_cutters() {
        let base = cube();
        let away = Mat4::from_translation(Vec3::X * 10.0);
        let same = cut(&base, &[(Op::Subtract, cube(), away)]).unwrap();
        assert!((volume(&same) - 8.0).abs() < 1e-3);
        assert!(cut(&base, &[(Op::Intersect, cube(), away)]).is_none());
        let huge = Mat4::from_scale(Vec3::splat(3.0));
        assert!(cut(&base, &[(Op::Subtract, cube(), huge)]).is_none());
        for flat in [Primitive::Disc, Primitive::Square] {
            let same = cut(&base, &[(Op::Subtract, flat.mesh(), Mat4::IDENTITY)]).unwrap();
            assert!((volume(&same) - 8.0).abs() < 1e-3);
        }
        let squashed = Mat4::from_scale(Vec3::new(1.0, 0.0, 1.0));
        let same = cut(&base, &[(Op::Subtract, cube(), squashed)]).unwrap();
        assert!((volume(&same) - 8.0).abs() < 1e-3);
    }

    #[test]
    fn curved_solids_cut_cleanly() {
        // A torus clipped to the half space x < 0 keeps half its volume.
        let torus = Primitive::Torus.mesh();
        let half =
            Mat4::from_translation(Vec3::new(-5.0, 0.0, 0.0)) * Mat4::from_scale(Vec3::splat(5.0));
        let left = cut(&torus, &[(Op::Intersect, cube(), half)]).unwrap();
        let ratio = volume(&left) / volume(&torus);
        assert!((ratio - 0.5).abs() < 0.01, "{ratio}");
        // A sphere with the middle drilled out: less than before, still something.
        let ball = Primitive::Sphere.mesh();
        let drill = Mat4::from_scale(Vec3::new(0.5, 2.0, 0.5));
        let ring = cut(&ball, &[(Op::Subtract, Primitive::Cylinder.mesh(), drill)]).unwrap();
        let ratio = volume(&ring) / volume(&ball);
        assert!((0.5..0.8).contains(&ratio), "{ratio}");
    }

    #[test]
    fn faces_in_one_plane_are_kept_once_or_not_at_all() {
        let base = cube();
        let same = |op| cut(&base, &[(op, cube(), Mat4::IDENTITY)]);
        assert!(same(Op::Subtract).is_none());
        let both = same(Op::Intersect).unwrap();
        assert!((volume(&both) - 8.0).abs() < 1e-3, "{}", volume(&both));
        let area: f32 = both
            .indices
            .as_chunks::<3>()
            .0
            .iter()
            .map(|t| {
                let [a, b, c] = [0, 1, 2].map(|i| both.positions[t[i] as usize]);
                (b - a).cross(c - a).length() * 0.5
            })
            .sum();
        assert!((area - 24.0).abs() < 1e-3, "one copy of each face: {area}");
        // Touching from outside takes nothing away and shares nothing.
        let beside = Mat4::from_translation(Vec3::X * 2.0);
        let kept = cut(&base, &[(Op::Subtract, cube(), beside)]).unwrap();
        assert!((volume(&kept) - 8.0).abs() < 1e-3, "{}", volume(&kept));
    }
}
