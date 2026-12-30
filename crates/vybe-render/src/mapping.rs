//! How a point on an object becomes a point in a texture's space, by Bryce's mapping modes
//! (`docs/formats/texture.md`, "Mapping", after @0x55f440). Shared by the viewport's baked
//! textures and the ray tracer.

use glam::Vec3;
use vybe_core::material::picture_repeats;
use vybe_core::mesh::Primitive;
use vybe_core::scene::DEFAULT_OBJECT_SCALE;
use vybe_formats::texture::{Texture, mirror};

/// Bryce's mapping modes (the texture's base block).
pub mod mode {
    pub const OBJECT: u32 = 0;
    pub const WORLD: u32 = 1;
    pub const PARAMETRIC: u32 = 2;
    pub const PARAMETRIC_SCALED: u32 = 3;
    /// The highest mode Bryce has (Object Front).
    pub const LAST: u32 = 10;
    pub const WORLD_TOP: u32 = 4;
    pub const SPHERICAL: u32 = 5;
    pub const CYLINDRICAL: u32 = 6;
    /// Longitude and latitude of the surface normal.
    pub const NORMAL: u32 = 7;
    /// A point thrown about by noise.
    pub const RANDOM: u32 = 8;
    pub const OBJECT_TOP: u32 = 9;
    pub const OBJECT_FRONT: u32 = 10;
}

/// What Bryce halves object extents and world units by.
const HALF: f32 = 0.5;

/// Whether a mapping mode is measured in world units.
pub fn is_world_mapping(mapping: u32) -> bool {
    matches!(mapping, mode::WORLD | mode::WORLD_TOP)
}

/// How an object-space point (a world point for world mappings) turns into mapping space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct MappingSpace {
    mapping: u32,
    bounds: (Vec3, Vec3),
    /// The basic shape, whose surface Parametric follows.
    shape: Option<Primitive>,
    /// The object's size in Bryce units, for Parametric Scaled.
    size: Vec3,
}

impl MappingSpace {
    /// The space for Bryce `mapping` mode on an object with these object-space bounds. World
    /// mappings ignore the object: give them world points.
    pub fn new(mapping: u32, bounds: (Vec3, Vec3)) -> Self {
        Self {
            mapping,
            bounds,
            shape: None,
            size: Vec3::ONE,
        }
    }

    /// The same space on an object of this `shape` and object scale.
    pub fn on(mut self, shape: Option<Primitive>, object_scale: Vec3) -> Self {
        self.shape = shape;
        self.size = object_scale.abs() / DEFAULT_OBJECT_SCALE;
        self
    }

    /// Where `p` is in mapping space, before the texture's own scale.
    fn map(&self, p: Vec3) -> Vec3 {
        let (min, max) = self.bounds;
        // Bryce's world is left-handed, so its z runs the other way.
        let bryce = Vec3::new(p.x, p.y, -p.z);
        let world = bryce / DEFAULT_OBJECT_SCALE * HALF;
        match self.mapping {
            mode::WORLD => world,
            mode::WORLD_TOP => world,
            // Round the object's own y axis (not its middle), and up it.
            mode::SPHERICAL => {
                let up = bryce.normalize_or(Vec3::Y).y.clamp(-1.0, 1.0);
                Vec3::new(turn(bryce), 1.0 - up.acos() / std::f32::consts::PI, 1.0)
            }
            mode::CYLINDRICAL => {
                let height = max.y - min.y;
                let height = if height > 0.0 { height } else { 1.0 };
                Vec3::new(turn(bryce), (p.y - min.y) / height, 1.0)
            }
            mode::PARAMETRIC | mode::PARAMETRIC_SCALED => {
                let kind = PictureWrap::around(self.shape);
                let center = (min + max) * 0.5;
                let half = ((max - min) * 0.5).max(Vec3::splat(1e-6));
                let (u, v) = surface_uv(kind, (p - center) / half);
                let uv = Vec3::new(u, v, 1.0);
                if self.mapping == mode::PARAMETRIC_SCALED {
                    uv * self.size * HALF
                } else {
                    uv
                }
            }
            // Object Space, and the modes vybe3d draws like it: each axis over the object's
            // extent along it, from the object's origin.
            _ => {
                let extent = max - min;
                bryce / Vec3::from_array(extent.to_array().map(|e| if e > 0.0 { e } else { 1.0 }))
            }
        }
    }

    /// In the modes wrapped round a surface, the unit directions on it, at object-space point
    /// `p` with normal `n`, in which the mapping's u and v grow: the axes a bump gradient is
    /// found along (@0x5b10c0). `None` for the other modes, and where u and v have no
    /// direction (a pole).
    pub fn tangents(&self, p: Vec3, n: Vec3) -> Option<[Vec3; 2]> {
        if !matches!(
            self.mapping,
            mode::PARAMETRIC | mode::PARAMETRIC_SCALED | mode::SPHERICAL | mode::CYLINDRICAL
        ) {
            return None;
        }
        let a = n.try_normalize()?.any_orthonormal_vector();
        let b = n.normalize().cross(a);
        let step = (self.bounds.1 - self.bounds.0).max_element().max(1e-3) * TANGENT_STEP;
        let here = self.map(p);
        // How u and v change along a direction, taking the short way round where they wrap.
        let along = |d: Vec3| {
            let m = self.map(p + d * step) - here;
            [m.x - m.x.round(), m.y - m.y.round()]
        };
        let (da, db) = (along(a), along(b));
        let det = da[0] * db[1] - db[0] * da[1];
        if det == 0.0 || !det.is_finite() {
            return None;
        }
        let u = (a * db[1] - b * da[1]) / det;
        // Bryce's second direction is the object's up axis, not one lying on the surface
        // (@0x55f440, traced on a sphere): it leans out of it by the latitude.
        let upright = matches!(self.mapping, mode::SPHERICAL | mode::CYLINDRICAL)
            || self.shape == Some(Primitive::Sphere);
        let v = if upright {
            Vec3::Y
        } else {
            (b * da[0] - a * db[0]) / det
        };
        Some([u.try_normalize()?, v.try_normalize()?])
    }

    /// Turns a texture's bump gradient, found along the mapping's axes, to run along the
    /// points': a mirrored axis mirrors its slope too.
    pub fn orient(&self, gradient: &mut [f64; 3]) {
        match self.mapping {
            mode::WORLD_TOP => {
                *gradient = [gradient[0], 0.0, -gradient[1]];
            }
            mode::PARAMETRIC | mode::PARAMETRIC_SCALED | mode::SPHERICAL | mode::CYLINDRICAL => {}
            _ => gradient[2] = -gradient[2],
        }
    }
}

/// How far round the y axis a point in Bryce's axes is, from −¼ to ¾ of a turn: 0 towards its
/// +z, ¼ towards its −x.
fn turn(bryce: Vec3) -> f32 {
    let turn = (-bryce.x).atan2(bryce.z) / std::f32::consts::TAU;
    if turn < -0.25 { turn + 1.0 } else { turn }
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
    /// A point becomes `n = (p − center) · inverse_half`.
    pub center: Vec3,
    pub inverse_half: Vec3,
    /// For projections: the image coordinate is `(n · 0.5 + offset) · repeats`.
    pub offset: [f32; 2],
    /// Images across (u) and up (v).
    pub repeats: [f32; 2],
    /// Laid out in the world: the ray tracer gives it world points.
    pub world: bool,
    /// Every other image is turned over.
    pub mirrored: bool,
    /// An Object Top or Front picture on a sphere covers only the half towards it (upper,
    /// front): the other half reads the single point the texture is moved by (@0x55f440).
    pub half: bool,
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
    /// Projected from above.
    Top = 5,
}

impl PictureWrap {
    /// The way a shape's surface is wrapped.
    fn around(shape: Option<Primitive>) -> Self {
        match shape {
            Some(Primitive::Sphere) => Self::Sphere,
            Some(Primitive::Cube) => Self::Cube,
            Some(Primitive::Disc | Primitive::Square) => Self::Flat,
            _ => Self::Cylinder,
        }
    }
}

impl PictureFrame {
    /// For a picture with Bryce `mapping` mode, `scale` and `shift` on an object of this
    /// `shape` (`None`: not a basic shape) with these object-space bounds and object scale.
    /// `plane` marks an infinite plane, which tiles the picture over the world.
    pub fn new(
        mapping: u32,
        scale: [f64; 3],
        shift: [f64; 3],
        shape: Option<Primitive>,
        (min, max): (Vec3, Vec3),
        object_scale: Vec3,
        plane: bool,
    ) -> Self {
        let finite = |v: f64| if v.is_finite() { v } else { 0.0 };
        let repeats = [scale[0], scale[1]].map(|s| picture_repeats(finite(s)) as f32);
        let shift = [shift[0], shift[1]].map(|s| finite(s) as f32);
        let half = ((max - min) * 0.5).max(Vec3::splat(1e-6));
        let size = object_scale.abs().max(Vec3::splat(1e-6)) / DEFAULT_OBJECT_SCALE;
        // `offset` is applied before the repeats.
        let offset = |base: [f32; 2]| {
            [0, 1].map(|i| {
                if repeats[i] == 0.0 {
                    0.0
                } else {
                    (base[i] + shift[i]) / repeats[i]
                }
            })
        };
        let projected = |kind, inverse_half: Vec3, base: [f32; 2], world| Self {
            kind,
            center: Vec3::ZERO,
            inverse_half,
            offset: offset(base),
            repeats,
            world,
            mirrored: false,
            half: false,
        };
        if plane || is_world_mapping(mapping) {
            let kind = if plane || mapping == mode::WORLD_TOP {
                PictureWrap::Top
            } else {
                PictureWrap::Front
            };
            // Without a world point (the viewport) the object's size stands in for it.
            let units = if plane { Vec3::ONE } else { size };
            // Bryce turns a World Space picture's v over.
            let flip = if kind == PictureWrap::Front {
                -1.0
            } else {
                1.0
            };
            return projected(kind, units * Vec3::new(1.0, flip, 1.0), [0.0; 2], true);
        }
        match mapping {
            mode::PARAMETRIC | mode::PARAMETRIC_SCALED | mode::SPHERICAL | mode::CYLINDRICAL => {
                let kind = match mapping {
                    mode::SPHERICAL => PictureWrap::Sphere,
                    mode::CYLINDRICAL => PictureWrap::Cylinder,
                    _ => PictureWrap::around(shape),
                };
                let repeats = if mapping == mode::PARAMETRIC_SCALED {
                    [repeats[0] * size.x * HALF, repeats[1] * size.y * HALF]
                } else {
                    repeats
                };
                Self {
                    kind,
                    center: (min + max) * 0.5,
                    inverse_half: half.recip(),
                    offset: offset([0.0; 2]),
                    repeats,
                    world: false,
                    mirrored: false,
                    half: false,
                }
            }
            mode::OBJECT_TOP | mode::OBJECT_FRONT => {
                let kind = if mapping == mode::OBJECT_TOP {
                    PictureWrap::Top
                } else {
                    PictureWrap::Front
                };
                Self {
                    center: (min + max) * 0.5,
                    half: shape == Some(Primitive::Sphere),
                    ..projected(kind, half.recip(), [0.5; 2], false)
                }
            }
            // Object Space lays pictures on from above.
            _ => projected(PictureWrap::Top, half.recip(), [0.0; 2], false),
        }
    }

    /// The same frame with every other image turned over, if `mirrored`.
    pub fn mirrored(self, mirrored: bool) -> Self {
        Self { mirrored, ..self }
    }

    /// The directions (unit, in the space the picture is laid out in) in which `u` and `v`
    /// grow across the surface at a point; zero where one doesn't.
    pub fn tangents(&self, local: Vec3, world: Vec3) -> [Vec3; 2] {
        // Small against a shape's half size, large enough for f32.
        const STEP: f32 = 1e-3;
        let step = Vec3::splat(STEP) / self.inverse_half.abs().max(Vec3::splat(1e-6));
        let mut slopes = [Vec3::ZERO; 2];
        for axis in 0..3 {
            let mut d = Vec3::ZERO;
            d[axis] = step[axis];
            let (u1, v1) = self.uv(local + d, world + d);
            let (u0, v0) = self.uv(local - d, world - d);
            for (i, (a, b)) in [(u0, u1), (v0, v1)].into_iter().enumerate() {
                let repeats = f64::from(self.repeats[i]);
                let mut change = b - a;
                // Across the seam where a wrapped picture starts over.
                if repeats > 0.0 && !self.mirrored {
                    change -= repeats * (change / repeats).round();
                }
                slopes[i][axis] = (change / f64::from(2.0 * step[axis])) as f32;
            }
        }
        if self.kind == PictureWrap::Sphere {
            // As for procedural textures: up the object, not up the surface.
            slopes[1] = Vec3::Y;
        }
        slopes.map(Vec3::normalize_or_zero)
    }

    /// Where a surface point falls, in images: `u` to the right, `v` upwards. The point is
    /// given in object and in world space.
    pub fn uv(&self, local: Vec3, world: Vec3) -> (f64, f64) {
        let n = if self.world {
            // One unit of `n` is half a default-sized object.
            world / DEFAULT_OBJECT_SCALE * Vec3::new(1.0, self.inverse_half.y.signum(), 1.0)
        } else {
            (local - self.center) * self.inverse_half
        };
        // The far half from the picture: below for Top, behind (Bryce's +z) for Front.
        let far = match self.kind {
            PictureWrap::Top => n.y < 0.0,
            _ => n.z < 0.0,
        };
        if self.half && far {
            // What `offset` holds, less the centring a projection adds.
            let at = [0, 1].map(|i| f64::from(self.offset[i] * self.repeats[i] - 0.5));
            return (at[0], at[1]);
        }
        let (u, v) = match self.kind {
            PictureWrap::Front => (n.x * 0.5 + self.offset[0], n.y * 0.5 + self.offset[1]),
            PictureWrap::Top => (n.x * 0.5 + self.offset[0], -n.z * 0.5 + self.offset[1]),
            wrap => {
                let (u, v) = surface_uv(wrap, n);
                (u + self.offset[0], v + self.offset[1])
            }
        };
        let at = [u * self.repeats[0], v * self.repeats[1]].map(f64::from);
        if self.mirrored {
            (mirror(at[0]), mirror(at[1]))
        } else {
            (at[0], at[1])
        }
    }
}

/// The surface coordinates (0..1 each way) of a point `n` of a shape spanning −1..1.
fn surface_uv(wrap: PictureWrap, n: Vec3) -> (f32, f32) {
    // Starts a quarter turn round, which puts the Earth scene's continents where Bryce has
    // them.
    let around = (n.x.atan2(n.z) / std::f32::consts::TAU + 0.75).fract();
    let unit = |v: f32| (v + 1.0) * 0.5;
    // Caps and the top of a torus sit exactly on the image's edge, where filtering would
    // blend it with the opposite edge.
    let inside = |v: f32| v.clamp(PICTURE_EDGE, 1.0 - PICTURE_EDGE);
    match wrap {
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
        PictureWrap::Front => (unit(n.x), unit(n.y)),
        PictureWrap::Top => (unit(n.x), unit(-n.z)),
    }
}

/// How far inside the image's top and bottom edges wrapped pictures stay.
const PICTURE_EDGE: f32 = 1.0 / 512.0;

/// Where an object-space point falls in texture space: into mapping space, then placed by the
/// texture's base block ([`Texture::place`]).
pub fn texture_point(p: Vec3, space: &MappingSpace, texture: &Texture) -> [f64; 3] {
    place(space.mapping, texture, space.map(p))
}

/// The mapped point `m` as `texture` is evaluated at it: scaled, turned and moved, then, in
/// every mode but Object and World Space, with the third coordinate set to 1 (@0x55f440).
pub fn place(mapping: u32, texture: &Texture, m: Vec3) -> [f64; 3] {
    let [mut x, mut y, z] = texture.place(m.to_array().map(f64::from));
    if texture.mirrored {
        (x, y) = (mirror(x), mirror(y));
    }
    match mapping {
        mode::WORLD_TOP => [x, z, 1.0],
        mode::PARAMETRIC..=mode::LAST => [x, y, 1.0],
        _ => [x, y, z],
    }
}

/// How far apart, in the object's largest extent, the points a tangent is measured from are.
const TANGENT_STEP: f32 = 1e-4;

/// Where the mapping of mode [`mode::NORMAL`] puts an object-space normal: its longitude
/// (−¼ to ¾ of a turn) and latitude (0 pointing down, 1 up), in Bryce's left-handed axes.
pub fn normal_point(normal: Vec3) -> Vec3 {
    let n = normal.normalize_or(Vec3::Y);
    let mut turn = (-n.x).atan2(-n.z) / std::f32::consts::TAU;
    if turn < -0.25 {
        turn += 1.0;
    }
    let up = 1.0 - n.y.clamp(-1.0, 1.0).acos() / std::f32::consts::PI;
    Vec3::new(turn, up, 1.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spherical_and_cylindrical_go_round_the_objects_axis_and_up_it() {
        // An object standing on its origin: its middle is at y = 1.
        let bounds = (Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 2.0, 1.0));
        let at = |mapping, p| MappingSpace::new(mapping, bounds).map(p);
        // vybe3d's −z is Bryce's +z, where the turn starts.
        for (p, round) in [
            (Vec3::new(0.0, 0.5, -1.0), 0.0),
            (Vec3::new(-1.0, 0.5, 0.0), 0.25),
            (Vec3::new(0.0, 0.5, 1.0), 0.5),
            (Vec3::new(1.0, 0.5, -1e-6), -0.25),
        ] {
            let m = at(mode::CYLINDRICAL, p);
            assert!((m.x - round).abs() < 1e-4, "{p}: {m}");
            assert_eq!((m.y, m.z), (0.25, 1.0), "{p}");
        }
        assert!((at(mode::SPHERICAL, Vec3::Y).y - 1.0).abs() < 1e-4);
        assert!((at(mode::SPHERICAL, Vec3::X).y - 0.5).abs() < 1e-4);
        // Flat things have no height to divide by.
        let flat = MappingSpace::new(mode::CYLINDRICAL, (Vec3::ZERO, Vec3::ZERO));
        assert!(flat.map(Vec3::ZERO).is_finite());
    }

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

    fn by(scale: [f64; 3]) -> Texture {
        Texture {
            scale,
            ..Default::default()
        }
    }

    fn near(got: [f64; 3], want: [f64; 3]) -> bool {
        got.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-5)
    }

    fn close(a: (f64, f64), b: (f64, f64)) -> bool {
        (a.0 - b.0).abs() < 1e-5 && (a.1 - b.1).abs() < 1e-5
    }

    #[test]
    fn object_space_divides_each_axis_by_the_extent() {
        let b = (Vec3::new(-10.0, 0.0, -1.0), Vec3::new(10.0, 2.0, 1.0));
        let space = MappingSpace::new(mode::OBJECT, b);
        let p = texture_point(Vec3::new(10.0, 1.0, 1.0), &space, &by([2.0, 1.0, 0.0]));
        // z runs the other way, and a zero scale counts as 1.
        assert!(near(p, [1.0, 0.5, -0.5]), "{p:?}");
        // The same shape at another size gets the same pattern.
        let small = MappingSpace::new(mode::OBJECT, (b.0 / 10.0, b.1 / 10.0));
        let q = texture_point(Vec3::new(1.0, 0.1, 0.1), &small, &by([2.0, 1.0, 0.0]));
        assert!(near(q, p), "{q:?}");
        // A flat shape doesn't divide by nothing; unknown modes are Object Space.
        let flat = (Vec3::new(-1.0, 0.0, -1.0), Vec3::new(1.0, 0.0, 1.0));
        let f = texture_point(Vec3::X, &MappingSpace::new(99, flat), &by([1.0; 3]));
        assert!(near(f, [0.5, 0.0, 0.0]), "{f:?}");
    }

    #[test]
    fn parametric_follows_the_surface() {
        let b = (Vec3::splat(-1.0), Vec3::splat(1.0));
        let space = MappingSpace::new(mode::PARAMETRIC, b).on(Some(Primitive::Sphere), Vec3::ONE);
        let p = texture_point(Vec3::Z, &space, &by([2.0, 4.0, 3.0]));
        // The third coordinate is 1 whatever the texture's z scale.
        assert!(near(p, [1.5, 2.0, 1.0]), "{p:?}");
        // Scaled grows the pattern's count with the object.
        let size = Vec3::splat(DEFAULT_OBJECT_SCALE * 4.0);
        let scaled =
            MappingSpace::new(mode::PARAMETRIC_SCALED, b).on(Some(Primitive::Sphere), size);
        let q = texture_point(Vec3::Z, &scaled, &by([2.0, 4.0, 3.0]));
        assert!(near(q, [3.0, 4.0, 1.0]), "{q:?}");
    }

    #[test]
    fn only_object_and_world_space_keep_the_third_coordinate() {
        let t = by([2.0, 3.0, 0.125]);
        let m = Vec3::new(1.0, 2.0, 4.0);
        assert!(near(place(mode::OBJECT, &t, m), [2.0, 6.0, 0.5]));
        assert!(near(place(mode::WORLD, &t, m), [2.0, 6.0, 0.5]));
        for mapping in [2, 3, 5, 6, 7, 8, 9, 10] {
            assert!(near(place(mapping, &t, m), [2.0, 6.0, 1.0]), "{mapping}");
        }
        // From above: the scaled z stands in for y.
        assert!(near(place(mode::WORLD_TOP, &t, m), [2.0, 0.5, 1.0]));
    }

    #[test]
    fn tangents_run_the_way_u_and_v_grow() {
        let b = (Vec3::splat(-1.0), Vec3::splat(1.0));
        let space = MappingSpace::new(mode::PARAMETRIC, b).on(Some(Primitive::Sphere), Vec3::ONE);
        for p in [
            Vec3::X,
            Vec3::Z,
            Vec3::new(0.6, 0.0, -0.8),
            Vec3::new(-0.6, 0.6, 0.5),
        ] {
            let p = p.normalize();
            let [u, v] = space.tangents(p, p).unwrap();
            // Round the sphere along its surface; "up" is the object's axis, as Bryce has
            // it, even where that leans out of the surface.
            assert!(u.dot(p).abs() < 0.01 && u.y.abs() < 0.01, "{p}: {u}");
            assert_eq!(v, Vec3::Y, "{p}");
            let ahead = texture_point((p + u * 0.01).normalize(), &space, &by([1.0; 3]));
            let here = texture_point(p, &space, &by([1.0; 3]));
            assert!(ahead[0] > here[0], "{p}");
        }
        // Spherical and Cylindrical go up the axis on any shape.
        for mapping in [mode::SPHERICAL, mode::CYLINDRICAL] {
            let cube = MappingSpace::new(mapping, b).on(Some(Primitive::Cube), Vec3::ONE);
            let p = Vec3::new(1.0, 0.3, 0.2);
            assert_eq!(cube.tangents(p, Vec3::X).unwrap()[1], Vec3::Y);
        }
        // No direction at a pole, and none in the modes that use the slope as it is.
        assert!(space.tangents(Vec3::Y, Vec3::Y).is_none());
        assert!(space.tangents(Vec3::X, Vec3::ZERO).is_none());
        for mapping in [mode::OBJECT, mode::WORLD, mode::WORLD_TOP] {
            assert!(
                MappingSpace::new(mapping, b)
                    .tangents(Vec3::X, Vec3::X)
                    .is_none()
            );
        }
    }

    #[test]
    fn normal_mapping_is_the_normals_longitude_and_latitude() {
        let at = |n: Vec3| normal_point(n);
        assert!((at(Vec3::Y).y - 1.0).abs() < 1e-6);
        assert!(at(Vec3::NEG_Y).y.abs() < 1e-6);
        // Bryce's z runs the other way from ours.
        assert!((at(Vec3::NEG_Z) - Vec3::new(0.0, 0.5, 1.0)).length() < 1e-6);
        assert!((at(Vec3::NEG_X).x - 0.25).abs() < 1e-6);
        assert!((at(Vec3::Z).x - 0.5).abs() < 1e-6);
        assert_eq!(at(Vec3::ZERO), at(Vec3::Y));
    }

    #[test]
    fn world_mappings_take_world_points_whatever_the_object() {
        let b = (Vec3::splat(-1.0), Vec3::splat(1.0));
        let p = Vec3::new(1.0, 2.0, 3.0) * DEFAULT_OBJECT_SCALE;
        let world = texture_point(p, &MappingSpace::new(mode::WORLD, b), &by([1.0; 3]));
        assert!(near(world, [0.5, 1.0, -1.5]), "{world:?}");
        // From above, height plays no part.
        let top = texture_point(p, &MappingSpace::new(mode::WORLD_TOP, b), &by([1.0; 3]));
        assert!(near(top, [0.5, -1.5, 1.0]), "{top:?}");
    }

    #[test]
    fn a_mirrored_axis_mirrors_the_bump_slope() {
        let cube = (Vec3::splat(-1.0), Vec3::splat(1.0));
        let slope = |mapping| {
            let mut g = [1.0, 2.0, 3.0];
            MappingSpace::new(mapping, cube).orient(&mut g);
            g
        };
        assert_eq!(slope(mode::OBJECT), [1.0, 2.0, -3.0]);
        assert_eq!(slope(mode::WORLD), [1.0, 2.0, -3.0]);
        assert_eq!(slope(mode::WORLD_TOP), [1.0, 0.0, -2.0]);
        assert_eq!(slope(mode::PARAMETRIC), [1.0, 2.0, 3.0]);
    }

    /// The picture frame on a shape spanning −1..1, `repeats` images across.
    fn frame(mapping: u32, shape: Option<Primitive>, repeats: f64) -> PictureFrame {
        let b = (Vec3::splat(-1.0), Vec3::splat(1.0));
        let s = vybe_core::material::picture_scale(repeats);
        let size = Vec3::splat(DEFAULT_OBJECT_SCALE);
        PictureFrame::new(mapping, [s; 3], [0.0; 3], shape, b, size, false)
    }

    #[test]
    fn parametric_pictures_wrap_by_shape() {
        let at = |shape, p| frame(mode::PARAMETRIC, Some(shape), 1.0).uv(p, p);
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
            let frame = frame(mode::PARAMETRIC, Some(shape), 1.0);
            for y in [-1.0, 1.0] {
                let p = Vec3::new(0.0, y, 0.0);
                let v = frame.uv(p, p).1;
                assert!(v > 0.0 && v < 1.0, "{shape:?} at {y}: {v}");
            }
        }
    }

    #[test]
    fn projected_pictures_follow_the_mapping() {
        let at = |mapping, p: Vec3, world| frame(mapping, None, 2.0).uv(p, world);
        let p = Vec3::new(1.0, 0.5, -1.0);
        // Object Space: from above, from the object's origin.
        assert!(close(at(mode::OBJECT, p, Vec3::ZERO), (1.0, 1.0)));
        // Object Top and Front span the object from edge to edge.
        assert!(close(at(mode::OBJECT_TOP, p, Vec3::ZERO), (1.5, 1.5)));
        assert!(close(at(mode::OBJECT_FRONT, p, Vec3::ZERO), (1.5, 1.0)));
        // World mappings go by the world point, whatever the object.
        let w = Vec3::new(10.0, 20.0, -30.0);
        assert!(close(at(mode::WORLD, Vec3::ZERO, w), (1.0, -2.0)));
        assert!(close(at(mode::WORLD_TOP, Vec3::ZERO, w), (1.0, 3.0)));
        // The base block's shift is in images.
        let b = (Vec3::splat(-1.0), Vec3::splat(1.0));
        let moved = PictureFrame::new(0, [0.0; 3], [0.25, 0.0, 0.0], None, b, Vec3::ONE, false);
        assert!(close(moved.uv(Vec3::ZERO, Vec3::ZERO), (0.25, 0.0)));
        // A box with no size doesn't divide by zero.
        let none = (Vec3::ZERO, Vec3::ZERO);
        let (u, v) = PictureFrame::new(0, [f64::NAN; 3], [0.0; 3], None, none, Vec3::ZERO, false)
            .uv(Vec3::ZERO, Vec3::ZERO);
        assert!(u.is_finite() && v.is_finite());
    }

    #[test]
    fn a_mirrored_picture_turns_over_every_other_image_and_its_direction() {
        let plain = frame(mode::OBJECT_FRONT, None, 2.0);
        let turned = plain.mirrored(true);
        // Near the right edge: in the second image.
        let p = Vec3::new(0.75, -0.25, 0.0);
        let (u, v) = plain.uv(p, p);
        assert_eq!((u, v), (1.25, 0.25));
        assert_eq!(turned.uv(p, p), (0.75, 0.25));
        assert!(plain.tangents(p, p)[0].distance(Vec3::X) < 1e-3);
        assert!(turned.tangents(p, p)[0].distance(Vec3::NEG_X) < 1e-3);
        assert!(turned.tangents(p, p)[1].distance(Vec3::Y) < 1e-3);
    }

    #[test]
    fn front_and_top_pictures_cover_only_that_half_of_a_sphere() {
        let bounds = (Vec3::splat(-1.0), Vec3::splat(1.0));
        let frame = |mapping, shape, shift| {
            PictureFrame::new(
                mapping,
                [0.0; 3],
                shift,
                shape,
                bounds,
                Vec3::splat(20.0),
                false,
            )
        };
        let ball = Some(Primitive::Sphere);
        // Bryce's front is vybe3d's +z.
        let (front, back) = (Vec3::new(0.9, 0.2, 0.4), Vec3::new(0.9, 0.2, -0.4));
        let f = frame(mode::OBJECT_FRONT, ball, [0.0; 3]);
        assert!((f.uv(front, front).0 - 0.95).abs() < 1e-6);
        assert_eq!(f.uv(back, back), (0.0, 0.0));
        // The point it reads there moves with the texture.
        let moved = frame(mode::OBJECT_FRONT, ball, [0.25, 0.5, 0.0]);
        let (u, v) = moved.uv(back, back);
        assert!((u - 0.25).abs() < 1e-6 && (v - 0.5).abs() < 1e-6, "{u} {v}");
        // Top: the lower half.
        let t = frame(mode::OBJECT_TOP, ball, [0.0; 3]);
        let (above, below) = (Vec3::new(0.2, 0.4, 0.2), Vec3::new(0.2, -0.4, 0.2));
        assert!(t.uv(above, above) != (0.0, 0.0));
        assert_eq!(t.uv(below, below), (0.0, 0.0));
        // Other shapes are covered all round, and so is a sphere in Object Space.
        let cube = frame(mode::OBJECT_FRONT, Some(Primitive::Cube), [0.0; 3]);
        assert!((cube.uv(back, back).0 - 0.95).abs() < 1e-6);
        assert!(frame(mode::OBJECT, ball, [0.0; 3]).uv(below, below) != (0.0, 0.0));
    }
}
