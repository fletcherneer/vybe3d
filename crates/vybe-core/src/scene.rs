//! The editable scene: objects placed under a sky, plus the undo history over it.

use std::sync::Arc;

use glam::{EulerRot, Mat3, Mat4, Quat, Vec3};
use vybe_formats::Rgb;
use vybe_formats::material::Material;
use vybe_formats::sky::{Sky, SkyPreset, SunLight};
use vybe_formats::texture::Texture;

use crate::material::ObjectMaterial;
use crate::mesh::{Mesh, Primitive};
use crate::plane::{PlaneKind, plane_mesh};
use crate::project::PresetRef;
use crate::terrain::Terrain;

/// An object's permanent identity within its scene. It survives reordering, renaming,
/// undo and save/load; selection, drags, and later animation tracks and links refer to
/// objects by it, never by their position in the layer list.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, Default)]
pub struct ObjectId(pub u64);

impl ObjectId {
    /// Not yet added to a scene.
    pub const NONE: ObjectId = ObjectId(0);
}

/// Where an object's geometry comes from; decides how a project file stores it.
#[derive(Clone, Debug, PartialEq)]
pub enum Source {
    Primitive(Primitive),
    /// A file in the user's imported Bryce library, as a path relative to the data directory
    /// (e.g. `cd/OBJ Models/oldtree.obj`). Projects reference these instead of embedding them, so
    /// a project file never contains the CD's copyrighted data.
    Library(String),
    /// Geometry stored inside the project: files the user imported from elsewhere.
    Embedded,
    /// A terrain shaped in vybe3d (or edited from a library one): the project stores its
    /// heights, and the mesh is made from them.
    Terrain(Arc<Terrain>),
    /// An infinite plane (`plane.rs`): only its height counts.
    Plane(PlaneKind),
}

/// The scene's sky: every setting, plus the preset it started from (by library and name, so it
/// still matches when the library is reloaded or the project opened elsewhere).
#[derive(Clone, Debug, PartialEq)]
pub struct SceneSky {
    pub preset: Option<PresetRef>,
    pub sky: Sky,
    pub sun: SunLight,
    /// The textures shaping the cumulus and stratus layers ([`Sky::cloud_textures`]).
    pub clouds: [Option<Texture>; 2],
    /// For a sky out of a library scene, that file (relative to the library): where its cloud
    /// textures are read from, so projects needn't copy them.
    pub origin: Option<String>,
}

impl SceneSky {
    pub fn from_preset(library: &str, p: &SkyPreset) -> Self {
        let mut out = Self::new(
            Some(PresetRef {
                library: library.into(),
                name: p.name.clone(),
                id: Some(p.id),
            }),
            p.sky.clone(),
            p.sun.clone(),
        );
        out.clouds.clone_from(&p.clouds);
        out
    }

    /// A sky with `sun`, or a default sun when it's missing or has no direction.
    pub fn new(preset: Option<PresetRef>, sky: Sky, sun: Option<SunLight>) -> Self {
        let sun = sun
            .filter(|s| s.direction.iter().any(|v| *v != 0.0))
            .unwrap_or_else(default_sun);
        Self {
            preset,
            sky,
            sun,
            clouds: [None, None],
            origin: None,
        }
    }

    /// The preset's name, or "Custom sky".
    pub fn name(&self) -> &str {
        self.preset
            .as_ref()
            .map_or("Custom sky", |p| p.name.as_str())
    }

    /// Unit vector towards the sun. [`SunLight::direction`] is kept as Bryce stores it, in its
    /// left-handed frame, so z turns round here.
    pub fn sun_dir(&self) -> Vec3 {
        let d = self.sun.direction;
        Vec3::new(d[0] as f32, d[1] as f32, -d[2] as f32).normalize_or(Vec3::Y)
    }

    /// The light that actually lights the scene (@0x58ef90): the sun, or once it's below the
    /// horizon a moon opposite it, which is brighter the deeper the sun has sunk. The sky
    /// still draws the sun where [`Self::sun_dir`] says.
    pub fn key_light(&self) -> KeyLight {
        let dir = self.sun_dir();
        let intensity = self.sun.intensity as f32 * SUN_INTENSITY_SCALE;
        if dir.y >= 0.0 {
            return KeyLight {
                dir,
                color: Vec3::from_array(self.sun.light_color.0),
                intensity,
            };
        }
        KeyLight {
            dir: -dir,
            color: (MOON_COLOR_PER_DEPTH * -dir.y).min(MOON_COLOR_MAX),
            intensity,
        }
    }
}

/// The directional light of a sky: see [`SceneSky::key_light`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct KeyLight {
    /// Unit vector towards the light.
    pub dir: Vec3,
    pub color: Vec3,
    pub intensity: f32,
}

/// What Bryce multiplies the sun's stored intensity by (@0x58ef90).
const SUN_INTENSITY_SCALE: f32 = 1.1255;
/// The moon's colour for each unit the sun's direction points down, and the most it gets.
const MOON_COLOR_PER_DEPTH: Vec3 = Vec3::new(0.5, 0.5, 0.625);
const MOON_COLOR_MAX: Vec3 = Vec3::new(0.374, 0.374, 0.438);

/// The scale new objects get. Shapes and imported models are sized to fit the cube [-1, 1]³, so
/// at this scale they're 20 units across.
pub const DEFAULT_OBJECT_SCALE: f32 = 10.0;

/// Flat shapes (disc, square) float this far above the ground so the two don't flicker where
/// they meet.
pub const FLAT_SHAPE_LIFT: f32 = 0.05;

/// A duplicate is placed beside its original, this many of its own widths to the right (just
/// over one, so the two don't touch).
pub const DUPLICATE_OFFSET: f32 = 1.1;

/// The sun used when a sky doesn't bring one: white, from the upper left.
pub fn default_sun() -> SunLight {
    SunLight {
        name: "sunlight".into(),
        light_color: Rgb([1.0; 3]),
        intensity: 1.0,
        disc_color: Rgb([1.0; 3]),
        halo_color: Rgb([1.0; 3]),
        direction: [-0.5, 0.5, 0.7],
        gel_texture: 0,
    }
}

#[derive(Clone)]
pub struct Object {
    /// Assigned by the scene ([`ObjectId::NONE`] until then).
    pub id: ObjectId,
    pub source: Source,
    pub name: String,
    pub mesh: Arc<Mesh>,
    pub position: Vec3,
    /// Euler angles in degrees, applied Y, then X, then Z.
    pub rotation: Vec3,
    pub scale: Vec3,
    /// Shear (or any other linear change) applied in the object's own space before scaling:
    /// identity except for objects from scene files whose placement isn't a plain rotation and
    /// scale (Bryce has a shear channel, and groups combine transforms).
    pub skew: Mat3,
    pub material: ObjectMaterial,
    pub visible: bool,
    /// Locked layers can't be picked, moved or deleted from the viewport.
    pub locked: bool,
    /// Parts of one model move, copy and go as one. Members sit together in the list.
    pub group: Option<Group>,
    /// Bryce's "negative" against the ground: the ray tracer opens the ground where this
    /// object is, and shows only what of it lies below, as the walls of the hole.
    pub cuts_ground: bool,
    /// The primitive an embedded mesh was cut from: textures still wrap it as one.
    pub cut_from: Option<Primitive>,
}

/// What the parts of one model share.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub id: u64,
    pub name: String,
}

impl PartialEq for Object {
    fn eq(&self, o: &Self) -> bool {
        Arc::ptr_eq(&self.mesh, &o.mesh)
            && self.id == o.id
            && self.source == o.source
            && self.name == o.name
            && self.position == o.position
            && self.rotation == o.rotation
            && self.scale == o.scale
            && self.skew == o.skew
            && self.material == o.material
            && self.visible == o.visible
            && self.locked == o.locked
            && self.group == o.group
            && self.cuts_ground == o.cuts_ground
            && self.cut_from == o.cut_from
    }
}

impl Object {
    /// The primitive the object is, or was cut from.
    pub fn primitive(&self) -> Option<Primitive> {
        match self.source {
            Source::Primitive(p) => Some(p),
            _ => self.cut_from,
        }
    }

    pub fn new(name: impl Into<String>, mesh: Arc<Mesh>, size: f32) -> Self {
        let material = ObjectMaterial::for_mesh(&mesh.colors);
        let mut o = Self {
            id: ObjectId::NONE,
            source: Source::Embedded,
            name: name.into(),
            mesh,
            position: Vec3::ZERO,
            rotation: Vec3::ZERO,
            scale: Vec3::splat(size),
            skew: Mat3::IDENTITY,
            material,
            visible: true,
            locked: false,
            group: None,
            cuts_ground: false,
            cut_from: None,
        };
        o.drop_to_ground();
        o
    }

    /// A new infinite plane of `kind` at its usual height, in its default material.
    pub fn plane(kind: PlaneKind) -> Self {
        Self {
            id: ObjectId::NONE,
            source: Source::Plane(kind),
            name: kind.name().into(),
            mesh: plane_mesh(),
            position: Vec3::new(0.0, kind.default_height(), 0.0),
            rotation: Vec3::ZERO,
            scale: Vec3::ONE,
            skew: Mat3::IDENTITY,
            material: ObjectMaterial {
                origin: None,
                preset: None,
                material: kind.default_material(),
                preview_color: None,
                textures: Vec::new(),
                edited: Vec::new(),
                pictures: Vec::new(),
            },
            visible: true,
            locked: false,
            group: None,
            cuts_ground: false,
            cut_from: None,
        }
    }

    /// The kind of infinite plane this is, if it is one.
    pub fn plane_kind(&self) -> Option<PlaneKind> {
        match self.source {
            Source::Plane(k) => Some(k),
            _ => None,
        }
    }

    /// An infinite plane: level, endless, placed by its height alone.
    pub fn is_infinite(&self) -> bool {
        self.plane_kind().is_some()
    }

    /// Object to world. A plane ignores everything but its height.
    pub fn matrix(&self) -> Mat4 {
        if self.is_infinite() {
            return Mat4::from_translation(Vec3::Y * self.position.y);
        }
        let r = self.rotation.map(f32::to_radians);
        Mat4::from_scale_rotation_translation(
            self.scale,
            Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z),
            self.position,
        ) * Mat4::from_mat3(self.skew)
    }

    /// World-space bounding box (of the transformed local box corners). A plane's is a
    /// default object's width around the middle of the world at its height, for framing it.
    pub fn bounds(&self) -> (Vec3, Vec3) {
        if self.is_infinite() {
            let s = DEFAULT_OBJECT_SCALE;
            let y = self.position.y;
            return (Vec3::new(-s, y, -s), Vec3::new(s, y, s));
        }
        let m = self.matrix();
        let (a, b) = (self.mesh.min, self.mesh.max);
        let mut lo = Vec3::splat(f32::MAX);
        let mut hi = Vec3::splat(f32::MIN);
        for i in 0..8 {
            let c = Vec3::new(
                if i & 1 == 0 { a.x } else { b.x },
                if i & 2 == 0 { a.y } else { b.y },
                if i & 4 == 0 { a.z } else { b.z },
            );
            let w = m.transform_point3(c);
            lo = lo.min(w);
            hi = hi.max(w);
        }
        (lo, hi)
    }

    /// Moves the object vertically so its lowest point rests on the ground (y = 0).
    /// Gives the object edited heights: it's made from them from now on.
    pub fn set_terrain(&mut self, terrain: Arc<Terrain>) {
        self.mesh = terrain.mesh();
        self.source = Source::Terrain(terrain);
    }

    pub fn drop_to_ground(&mut self) {
        if self.is_infinite() {
            return; // A plane stays at its height.
        }
        // Exact for the transformed vertices, not just the box: rotated spheres stay put.
        let m = self.matrix();
        let low = self
            .mesh
            .positions
            .iter()
            .map(|p| m.transform_point3(*p).y)
            .fold(f32::MAX, f32::min);
        if low.is_finite() {
            self.position.y -= low;
        }
    }

    /// Distance along a world-space ray to the nearest hit.
    pub fn raycast(&self, origin: Vec3, dir: Vec3) -> Option<f32> {
        let inv = self.matrix().inverse();
        // Not normalising the local direction keeps the hit parameter in world units.
        self.mesh
            .raycast(inv.transform_point3(origin), inv.transform_vector3(dir))
    }
}

/// Everything a project holds besides the view: the layers (bottom first), the sky, and which
/// object is selected.
/// A light besides the sun. Only scenes opened from Bryce have them so far: vybe3d can't add or
/// edit them yet, and the viewport doesn't draw their light.
#[derive(Clone, Debug, PartialEq)]
pub struct Light {
    pub name: String,
    pub kind: LightKind,
    /// The light's colour (display RGB, 0..1 as Bryce stores it, though it may go higher).
    pub color: [f32; 3],
    /// Strength before distance falloff: Bryce's light intensity.
    pub intensity: f32,
    /// The light's own space to the world: its position, and for a spotlight the cone's
    /// direction and shape (apex at y = 1, base of radius 1 at y = −1, light going down).
    pub matrix: Mat4,
    pub visible: bool,
    /// How it weakens with distance.
    pub dimming: Dimming,
    pub casts_shadows: bool,
    /// Bryce's "visible light": the lamp is also a ball in the picture, wearing this material
    /// (a glowing surface or a volume), and its beams show in light volumes.
    pub glow: Option<Box<Material>>,
    /// A radial light's gel: a textured material whose diffuse colour, read on a ball around
    /// the light, is what it shines in each direction, in place of [`Light::color`]'s tint.
    pub gel: Option<Box<ObjectMaterial>>,
}

/// How a light weakens over a distance of `d` Bryce units.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Dimming {
    /// 1 / (d + 1).
    #[default]
    Linear,
    /// 1 / (d + 1)².
    Squared,
    /// Not at all.
    None,
}

impl Dimming {
    /// The share of the light left at `d` Bryce units.
    pub fn at(self, d: f32) -> f32 {
        let linear = 1.0 / (d + 1.0);
        match self {
            Dimming::Linear => linear,
            Dimming::Squared => linear * linear,
            Dimming::None => 1.0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum LightKind {
    /// Shines in every direction (Bryce's radial light).
    Point,
    /// Shines within a cone; `falloff` is how it fades towards the cone's edge (0 = not at all,
    /// 1 = linearly, else as that power).
    Spot { falloff: f32 },
}

impl Light {
    /// The shape a visible lamp is seen as (a ball, or a spotlight's cone), unless it's
    /// switched off.
    pub fn shape(&self) -> Option<Object> {
        let material = self.glow.as_ref().filter(|_| self.visible)?;
        let primitive = match self.kind {
            LightKind::Point => Primitive::Sphere,
            LightKind::Spot { .. } => Primitive::Cone,
        };
        let mut shape = Object::new(self.name.clone(), primitive.mesh(), 1.0);
        shape.source = Source::Primitive(primitive);
        shape.position = self.matrix.w_axis.truncate();
        shape.skew = Mat3::from_mat4(self.matrix);
        shape.material.material = (**material).clone();
        Some(shape)
    }

    pub fn position(&self) -> Vec3 {
        self.matrix.w_axis.truncate()
    }
}

/// Light falls off with distance in Bryce units, which are this many vybe3d units: a Bryce
/// unit-sized object is [`DEFAULT_OBJECT_SCALE`] across in vybe3d.
pub const BRYCE_UNIT: f32 = DEFAULT_OBJECT_SCALE;

#[derive(Clone, PartialEq)]
pub struct Scene {
    pub objects: Vec<Object>,
    pub sky: Option<SceneSky>,
    /// Lights besides the sun.
    pub lights: Vec<Light>,
    pub selected: Option<ObjectId>,
    /// Whether there's ground at y = 0 when no ground plane is: vybe3d's documents have one,
    /// Bryce's don't (opened Bryce scenes without a ground plane show the sky all round).
    pub default_ground: bool,
    /// The highest object id handed out so far.
    next_id: u64,
}

impl Default for Scene {
    fn default() -> Self {
        Self {
            objects: Vec::new(),
            sky: None,
            lights: Vec::new(),
            selected: None,
            default_ground: true,
            next_id: 0,
        }
    }
}

impl Scene {
    /// A scene holding already-identified objects (a loaded project). Missing or clashing ids
    /// are reassigned.
    pub fn with_objects(objects: Vec<Object>) -> Self {
        let mut s = Self::default();
        for mut o in objects {
            if o.id == ObjectId::NONE || s.objects.iter().any(|x| x.id == o.id) {
                o.id = ObjectId::NONE;
            }
            let group = o.group.as_ref().map_or(0, |g| g.id);
            s.next_id = s.next_id.max(o.id.0).max(group);
            s.objects.push(o);
        }
        for i in 0..s.objects.len() {
            if s.objects[i].id == ObjectId::NONE {
                s.next_id += 1;
                s.objects[i].id = ObjectId(s.next_id);
            }
        }
        s
    }

    /// Same objects and sky: what undo and "unsaved changes" compare. The selection isn't
    /// content.
    pub fn same_content(&self, other: &Scene) -> bool {
        self.objects == other.objects
            && self.sky == other.sky
            && self.lights == other.lights
            && self.default_ground == other.default_ground
    }

    pub fn index_of(&self, id: ObjectId) -> Option<usize> {
        self.objects.iter().position(|o| o.id == id)
    }

    pub fn get(&self, id: ObjectId) -> Option<&Object> {
        self.objects.iter().find(|o| o.id == id)
    }

    pub fn get_mut(&mut self, id: ObjectId) -> Option<&mut Object> {
        self.objects.iter_mut().find(|o| o.id == id)
    }

    pub fn selected_object(&self) -> Option<&Object> {
        self.selected.and_then(|id| self.get(id))
    }

    pub fn selected_object_mut(&mut self) -> Option<&mut Object> {
        let id = self.selected?;
        self.get_mut(id)
    }

    /// Adds `o` on top, with a fresh id and a unique name, and selects it.
    pub fn add(&mut self, mut o: Object) -> ObjectId {
        self.next_id += 1;
        o.id = ObjectId(self.next_id);
        // Give it a unique name, like Bryce's "Sphere 2".
        let base = o.name.clone();
        let mut n = 1;
        while self.objects.iter().any(|x| x.name == o.name) {
            n += 1;
            o.name = format!("{base} {n}");
        }
        let id = o.id;
        self.objects.push(o);
        self.selected = Some(id);
        id
    }

    /// The nearest visible, unlocked object along a world-space ray, and the distance to it.
    /// Infinite planes are seen through: clicking the ground or the water means the empty
    /// scene (to deselect or orbit), and objects under water stay reachable.
    pub fn pick(&self, origin: Vec3, dir: Vec3) -> Option<(ObjectId, f32)> {
        self.objects
            .iter()
            .filter(|o| o.visible && !o.locked && !o.is_infinite())
            .filter_map(|o| o.raycast(origin, dir).map(|t| (o.id, t)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// The object and the others of its group, bottom first.
    pub fn members(&self, id: ObjectId) -> Vec<ObjectId> {
        let group = self.get(id).and_then(|o| o.group.as_ref()).map(|g| g.id);
        self.objects
            .iter()
            .filter(|o| {
                o.id == id || group.is_some_and(|g| o.group.as_ref().is_some_and(|x| x.id == g))
            })
            .map(|o| o.id)
            .collect()
    }

    /// Gives `id` the material `after`, along with the other parts of its model that looked
    /// the same (material and edited textures), so they go on doing so.
    pub fn restyle(&mut self, id: ObjectId, after: &ObjectMaterial) {
        let Some(before) = self.get(id).map(|o| o.material.clone()) else {
            return;
        };
        for part in self.members(id) {
            if let Some(o) = self.get_mut(part)
                && o.material.material == before.material
                && o.material.edited == before.edited
            {
                o.material.material = after.material.clone();
                o.material.edited = after.edited.clone();
            }
        }
    }

    /// The layers as listed: one id for each loose object or whole group, bottom first.
    pub fn layers(&self) -> Vec<ObjectId> {
        let mut seen = Vec::new();
        self.objects
            .iter()
            .filter(|o| match &o.group {
                Some(g) if seen.contains(&g.id) => false,
                Some(g) => {
                    seen.push(g.id);
                    true
                }
                None => true,
            })
            .map(|o| o.id)
            .collect()
    }

    /// Adds `parts` on top as one group (a single part stays loose) and selects it.
    pub fn add_group(&mut self, name: &str, parts: Vec<Object>) -> Option<ObjectId> {
        let grouped = parts.len() > 1;
        let base = if name.is_empty() { "Model" } else { name };
        let mut unique = base.to_owned();
        let mut n = 1;
        while self
            .objects
            .iter()
            .any(|o| o.name == unique || o.group.as_ref().is_some_and(|g| g.name == unique))
        {
            n += 1;
            unique = format!("{base} {n}");
        }
        self.next_id += 1;
        let group = Group {
            id: self.next_id,
            name: unique.clone(),
        };
        let mut first = None;
        for mut o in parts {
            if grouped {
                o.group = Some(group.clone());
            } else {
                o.name = unique.clone();
            }
            let id = self.add(o);
            first.get_or_insert(id);
        }
        self.selected = first.or(self.selected);
        first
    }

    /// Makes the parts of `id`'s group separate layers.
    pub fn ungroup(&mut self, id: ObjectId) {
        for m in self.members(id) {
            if let Some(o) = self.get_mut(m) {
                o.group = None;
            }
        }
    }

    /// The box around `id` and its group.
    pub fn group_bounds(&self, id: ObjectId) -> Option<(Vec3, Vec3)> {
        self.members(id)
            .into_iter()
            .filter_map(|m| self.get(m))
            .map(Object::bounds)
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }

    /// Where a group turns and grows from: the middle of its base.
    pub fn pivot(&self, id: ObjectId) -> Option<Vec3> {
        let (lo, hi) = self.group_bounds(id)?;
        Some(Vec3::new((lo.x + hi.x) * 0.5, lo.y, (lo.z + hi.z) * 0.5))
    }

    fn each_member(&mut self, id: ObjectId, mut change: impl FnMut(&mut Object)) {
        for m in self.members(id) {
            if let Some(o) = self.get_mut(m) {
                change(o);
            }
        }
    }

    /// Moves `id` and its group.
    pub fn translate(&mut self, id: ObjectId, by: Vec3) {
        self.each_member(id, |o| o.position += by);
    }

    /// Turns `id` and its group about the upright axis through [`Scene::pivot`].
    pub fn turn(&mut self, id: ObjectId, degrees: f32) {
        let Some(pivot) = self.pivot(id) else { return };
        let spin = Quat::from_rotation_y(degrees.to_radians());
        self.each_member(id, |o| {
            o.position = pivot + spin * (o.position - pivot);
            o.rotation.y = (o.rotation.y + degrees).rem_euclid(360.0);
        });
    }

    /// Scales `id` and its group about [`Scene::pivot`].
    pub fn resize(&mut self, id: ObjectId, factor: f32) {
        let Some(pivot) = self.pivot(id) else { return };
        if !(factor.is_finite() && factor > 0.0) {
            return;
        }
        self.each_member(id, |o| {
            o.position = pivot + (o.position - pivot) * factor;
            o.scale *= factor;
        });
    }

    /// Removes the object, with its group, unless it's locked.
    pub fn delete(&mut self, id: ObjectId) {
        if self.get(id).is_none_or(|o| o.locked) {
            return;
        }
        let gone = self.members(id);
        self.objects.retain(|o| !gone.contains(&o.id));
        if self.selected.is_some_and(|s| gone.contains(&s)) {
            self.selected = None;
        }
    }

    pub fn delete_selected(&mut self) {
        if let Some(id) = self.selected {
            self.delete(id);
        }
    }

    /// Adds a copy beside the object and selects it.
    pub fn duplicate(&mut self, id: ObjectId) -> Option<ObjectId> {
        if let Some(group) = self.get(id)?.group.clone() {
            let (lo, hi) = self.group_bounds(id)?;
            let parts = self
                .members(id)
                .into_iter()
                .filter_map(|m| self.get(m).cloned())
                .map(|mut o| {
                    o.position.x += (hi.x - lo.x) * DUPLICATE_OFFSET;
                    o.locked = false;
                    o
                })
                .collect();
            let base = match group.name.rsplit_once(' ') {
                Some((base, n)) if n.parse::<u32>().is_ok() => base,
                _ => &group.name,
            };
            return self.add_group(base, parts);
        }
        let mut o = self.get(id)?.clone();
        let (lo, hi) = o.bounds();
        o.position.x += (hi.x - lo.x) * DUPLICATE_OFFSET;
        o.locked = false;
        // Strip a trailing copy number so "Sphere 2" duplicates as "Sphere 3", not "Sphere 2 2".
        if let Some((base, n)) = o.name.rsplit_once(' ')
            && n.parse::<u32>().is_ok()
        {
            o.name = base.to_owned();
        }
        Some(self.add(o))
    }

    pub fn duplicate_selected(&mut self) {
        if let Some(id) = self.selected {
            self.duplicate(id);
        }
    }

    /// Moves the layer at `from` so it ends up at `to` (clamped), both counting [`layers`]:
    /// a group moves whole.
    ///
    /// [`layers`]: Scene::layers
    pub fn move_layer(&mut self, from: usize, to: usize) {
        let mut blocks: Vec<Vec<ObjectId>> = self
            .layers()
            .into_iter()
            .map(|id| self.members(id))
            .collect();
        if from >= blocks.len() {
            return;
        }
        let block = blocks.remove(from);
        blocks.insert(to.min(blocks.len()), block);
        let mut old = std::mem::take(&mut self.objects);
        for id in blocks.into_iter().flatten() {
            if let Some(i) = old.iter().position(|o| o.id == id) {
                self.objects.push(old.remove(i));
            }
        }
    }

    /// A visible ground plane, standing in for the default ground.
    pub fn has_ground_plane(&self) -> bool {
        self.objects
            .iter()
            .any(|o| o.visible && o.plane_kind() == Some(PlaneKind::Ground))
    }

    /// Whether the default ground shows: the scene has one and no ground plane replaces it.
    pub fn shows_default_ground(&self) -> bool {
        self.default_ground && !self.has_ground_plane()
    }

    /// The box around every visible object, if there are any. Infinite planes have no box and
    /// are left out.
    pub fn visible_bounds(&self) -> Option<(Vec3, Vec3)> {
        self.objects
            .iter()
            .filter(|o| o.visible && !o.is_infinite())
            .map(Object::bounds)
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
    }
}

/// The triangles in the distinct edited-terrain meshes `scenes` hold.
fn terrain_triangles(scenes: &[Scene]) -> usize {
    let mut seen = std::collections::HashSet::new();
    scenes
        .iter()
        .flat_map(|s| &s.objects)
        .filter(|o| matches!(o.source, Source::Terrain(_)) && seen.insert(Arc::as_ptr(&o.mesh)))
        .map(|o| o.mesh.triangle_count())
        .sum()
}

/// Snapshot undo. Each time the scene settles into new content, the previous content becomes
/// an undo step. Meshes are shared, so a snapshot costs only the objects' own fields.
#[derive(Default)]
pub struct History {
    undo: Vec<Scene>,
    redo: Vec<Scene>,
    committed: Scene,
    /// Steps kept, when the user has chosen.
    limit: Option<usize>,
}

impl History {
    const LIMIT: usize = 200;
    /// Every edit of a terrain makes a new mesh, so old steps also go once the terrains they
    /// hold pass this many triangles between them (about half a gigabyte).
    const TERRAIN_BUDGET: usize = 6_000_000;

    /// Records the scene as it is now. Call it whenever an edit is complete (not mid-drag or
    /// mid-typing): changes since the last call become one undo step.
    pub fn settle(&mut self, scene: &Scene) {
        if scene.same_content(&self.committed) {
            // Selection changes alone aren't undoable, but undo should restore the current one.
            self.committed.selected = scene.selected;
            return;
        }
        self.undo
            .push(std::mem::replace(&mut self.committed, scene.clone()));
        self.redo.clear();
        self.trim();
    }

    /// Keeps at most `steps` undo steps (at least one).
    pub fn set_limit(&mut self, steps: usize) {
        self.limit = Some(steps.max(1));
        self.trim();
    }

    fn trim(&mut self) {
        while self.undo.len() > self.limit.unwrap_or(Self::LIMIT)
            || (self.undo.len() > 1 && terrain_triangles(&self.undo) > Self::TERRAIN_BUDGET)
        {
            self.undo.remove(0);
        }
    }

    /// Starts a fresh history at `scene` (after New or Open).
    pub fn reset(&mut self, scene: &Scene) {
        *self = Self {
            committed: scene.clone(),
            limit: self.limit,
            ..Self::default()
        };
    }

    pub fn undo(&mut self, scene: &mut Scene) {
        if let Some(prev) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.committed, prev));
            *scene = self.committed.clone();
        }
    }

    pub fn redo(&mut self, scene: &mut Scene) {
        if let Some(next) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.committed, next));
            *scene = self.committed.clone();
        }
    }

    /// Applies a change that isn't an edit (data read in later) to every remembered scene, so
    /// it doesn't become an undo step and undoing doesn't take it away.
    pub fn amend(&mut self, mut change: impl FnMut(&mut Scene)) {
        self.undo
            .iter_mut()
            .chain(self.redo.iter_mut())
            .chain([&mut self.committed])
            .for_each(&mut change);
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

/// Whether an edit is complete enough to become an undo step: not while a mouse button is held
/// (a drag is one step) or a text field has the keyboard (typing a name is one step).
pub fn edit_settled(pointer_down: bool, typing: bool) -> bool {
    !pointer_down && !typing
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_visible_lamp_has_its_lights_shape_and_place() {
        let matrix = Mat4::from_translation(Vec3::new(1.0, 2.0, 3.0))
            * Mat4::from_rotation_z(0.5)
            * Mat4::from_scale(Vec3::splat(4.0));
        let mut lamp = Light {
            name: "lamp".into(),
            kind: LightKind::Point,
            color: [1.0; 3],
            intensity: 1.0,
            matrix,
            visible: true,
            dimming: Dimming::Linear,
            casts_shadows: true,
            glow: None,
            gel: None,
        };
        assert!(lamp.shape().is_none(), "not a visible light");
        lamp.glow = Some(Box::default());
        let ball = lamp.shape().unwrap();
        assert_eq!(ball.source, Source::Primitive(Primitive::Sphere));
        assert!(ball.matrix().abs_diff_eq(matrix, 1e-5));
        lamp.kind = LightKind::Spot { falloff: 1.0 };
        let cone = lamp.shape().unwrap();
        assert_eq!(cone.source, Source::Primitive(Primitive::Cone));
        lamp.visible = false;
        assert!(lamp.shape().is_none(), "switched off");
    }

    #[test]
    fn a_sun_below_the_horizon_hands_over_to_a_moon_opposite_it() {
        let lit = |direction: [f64; 3], intensity: f64| {
            let mut sun = default_sun();
            sun.direction = direction;
            sun.intensity = intensity;
            sun.light_color = Rgb([1.0, 0.5, 0.25]);
            SceneSky::new(None, Default::default(), Some(sun))
        };
        // Up, the horizon included: the sun itself, a little stronger than stored.
        for direction in [[0.0, 0.6, 0.8], [1.0, 0.0, 0.0]] {
            let sky = lit(direction, 2.0);
            let key = sky.key_light();
            assert_eq!(key.dir, sky.sun_dir());
            assert_eq!(key.color, Vec3::new(1.0, 0.5, 0.25));
            assert_eq!(key.intensity, 2.0 * SUN_INTENSITY_SCALE);
        }
        // Down: the exact opposite direction, in a colour that isn't the sun's.
        let sky = lit([0.8, -0.6, 0.0], 1.0);
        let key = sky.key_light();
        assert_eq!(key.dir, -sky.sun_dir());
        assert!(key.dir.y > 0.0);
        assert!((key.color - Vec3::new(0.3, 0.3, 0.375)).length() < 1e-5);
        // Far down it stops growing.
        assert_eq!(lit([0.0, -1.0, 0.0], 1.0).key_light().color, MOON_COLOR_MAX);
        // A switched-off sun leaves no moon either.
        assert_eq!(lit([0.0, -1.0, 0.0], 0.0).key_light().intensity, 0.0);
    }

    #[test]
    fn restyling_covers_the_parts_that_looked_the_same() {
        let part = |name: &str| Object::new(name, crate::mesh::Primitive::Cube.mesh(), 1.0);
        let mut other = part("c");
        other.material = ObjectMaterial::with_color([1.0, 0.0, 0.0]);
        let mut scene = Scene::default();
        scene.add_group("model", vec![part("a"), part("b"), other.clone()]);
        let first = scene.objects[0].id;
        let mut after = scene.objects[0].material.clone();
        after.add_texture();
        scene.restyle(first, &after);
        assert_eq!(scene.objects[1].material.edited, after.edited);
        assert_eq!(scene.objects[2].material, other.material);
    }

    #[test]
    fn planes_are_level_endless_and_placed_by_height() {
        use crate::plane::PlaneKind;
        let mut p = Object::plane(PlaneKind::Cloud);
        assert_eq!(p.plane_kind(), Some(PlaneKind::Cloud));
        assert!(p.is_infinite() && p.name == "Cloud plane");
        assert_eq!(p.position.y, PlaneKind::Cloud.default_height());
        // Turning, sizing or sliding it changes nothing; only the height counts.
        p.rotation = Vec3::new(30.0, 40.0, 50.0);
        p.scale = Vec3::splat(7.0);
        p.position = Vec3::new(5.0, 80.0, -9.0);
        assert_eq!(
            p.matrix(),
            Mat4::from_translation(Vec3::new(0.0, 80.0, 0.0))
        );
        p.drop_to_ground();
        assert_eq!(p.position.y, 80.0, "a plane stays at its height");
        let (lo, hi) = p.bounds();
        assert_eq!((lo.y, hi.y), (80.0, 80.0));
        assert!(
            hi.x - lo.x <= 2.0 * DEFAULT_OBJECT_SCALE,
            "a box to frame, not the plane"
        );
        assert!(!Object::new("Ball", Primitive::Sphere.mesh(), 1.0).is_infinite());
    }

    #[test]
    fn planes_are_left_out_of_bounds_and_picking() {
        use crate::plane::PlaneKind;
        let mut s = Scene::default();
        s.add(Object::plane(PlaneKind::Water));
        assert_eq!(s.visible_bounds(), None);
        assert!(!s.has_ground_plane());
        let ball = s.add(Object::new("Ball", Primitive::Sphere.mesh(), 1.0));
        let (lo, hi) = s.visible_bounds().unwrap();
        assert!(hi.x - lo.x < 3.0, "the ball's box only");
        // Straight down onto the water: nothing picked, the water is seen through...
        assert_eq!(s.pick(Vec3::new(50.0, 20.0, 50.0), -Vec3::Y), None);
        // ...to the ball beneath it.
        assert_eq!(
            s.pick(Vec3::new(0.0, 20.0, 0.0), -Vec3::Y).map(|h| h.0),
            Some(ball)
        );
        let g = s.add(Object::plane(PlaneKind::Ground));
        assert!(s.has_ground_plane());
        s.get_mut(g).unwrap().visible = false;
        assert!(!s.has_ground_plane(), "a hidden ground plane doesn't count");
        assert!(s.shows_default_ground());
        s.default_ground = false;
        assert!(
            !s.shows_default_ground(),
            "a Bryce scene has no default ground"
        );
        assert!(
            !s.same_content(&Scene::default()),
            "the ground setting is content"
        );
    }
    use crate::mesh::Primitive;

    fn names(s: &Scene) -> Vec<&str> {
        s.objects.iter().map(|o| o.name.as_str()).collect()
    }

    fn cube(s: &mut Scene) -> ObjectId {
        s.add(Object::new("Cube", Primitive::Cube.mesh(), 1.0))
    }

    #[test]
    fn layer_order_keeps_the_selection_on_its_object() {
        let mut s = Scene::default();
        let ids: Vec<ObjectId> = (0..4).map(|_| cube(&mut s)).collect();
        assert_eq!(names(&s), ["Cube", "Cube 2", "Cube 3", "Cube 4"]);
        assert_eq!(s.selected, Some(ids[3]), "adding selects");
        s.selected = Some(ids[1]);
        s.move_layer(1, 3);
        assert_eq!(names(&s), ["Cube", "Cube 3", "Cube 4", "Cube 2"]);
        assert_eq!(s.selected_object().unwrap().name, "Cube 2");
        s.move_layer(3, 0);
        s.move_layer(9, 0); // out of range: ignored
        assert_eq!(names(&s), ["Cube 2", "Cube", "Cube 3", "Cube 4"]);
        assert_eq!(s.selected_object().unwrap().name, "Cube 2");
        // Deleting another layer leaves the selection alone; deleting it clears it.
        s.delete(ids[0]);
        assert_eq!(s.selected, Some(ids[1]));
        s.delete_selected();
        assert_eq!(s.selected, None);
        assert_eq!(names(&s), ["Cube 3", "Cube 4"]);
        // "Cube 4" duplicates under the base name, which the deletes freed up.
        let copy = s.duplicate(ids[3]).unwrap();
        assert_eq!(s.get(copy).unwrap().name, "Cube");
        assert_eq!(s.selected, Some(copy));
        assert_eq!(s.duplicate(ObjectId(999)), None);
        s.delete(ObjectId(999)); // unknown: ignored
        assert_eq!(s.objects.len(), 3);
    }

    #[test]
    fn ids_are_permanent_and_unique() {
        let mut s = Scene::default();
        let a = cube(&mut s);
        cube(&mut s);
        s.duplicate(a);
        let ids: Vec<u64> = s.objects.iter().map(|o| o.id.0).collect();
        assert_eq!(ids, [1, 2, 3]);
        s.move_layer(2, 0);
        s.delete(ObjectId(1));
        assert_eq!(s.objects.iter().map(|o| o.id.0).collect::<Vec<_>>(), [3, 2]);
        assert_eq!(cube(&mut s), ObjectId(4), "ids are never reused");

        // Loading keeps ids, fixes clashes and zeros, and continues numbering after the highest.
        let mut objs = s.objects.clone();
        objs[1].id = ObjectId(3);
        objs.push(Object::new("New", Primitive::Cube.mesh(), 1.0));
        let mut l = Scene::with_objects(objs);
        assert_eq!(
            l.objects.iter().map(|o| o.id.0).collect::<Vec<_>>(),
            [3, 5, 4, 6]
        );
        assert_eq!(cube(&mut l), ObjectId(7));
    }

    #[test]
    fn locked_objects_resist_picks_and_deletes() {
        let mut s = Scene::default();
        let id = cube(&mut s);
        s.get_mut(id).unwrap().locked = true;
        assert_eq!(s.pick(Vec3::new(0.0, 50.0, 0.0), Vec3::NEG_Y), None);
        s.delete(id);
        assert_eq!(s.objects.len(), 1);
    }

    #[test]
    fn placement_picking_and_undo() {
        let mut s = Scene::default();
        let mut h = History::default();
        s.add(Object::new("Sphere", Primitive::Sphere.mesh(), 5.0));
        assert!(
            (s.objects[0].position.y - 5.0).abs() < 1e-4,
            "rests on the ground"
        );
        h.settle(&s);
        let b = s.add(Object::new("Sphere", Primitive::Sphere.mesh(), 5.0));
        assert_eq!(s.objects[1].name, "Sphere 2");
        s.get_mut(b).unwrap().position.x = 20.0;
        h.settle(&s);
        let hit = s.pick(Vec3::new(20.0, 50.0, 0.0), Vec3::NEG_Y).unwrap();
        assert_eq!(hit.0, b);
        assert!((hit.1 - 40.0).abs() < 0.1, "t in world units: {}", hit.1);
        h.undo(&mut s);
        assert_eq!(s.objects.len(), 1);
        h.redo(&mut s);
        assert_eq!(s.objects.len(), 2);
        // Straight through a pole vertex.
        let t = s.objects[0]
            .raycast(Vec3::new(0.0, 50.0, 0.0), Vec3::NEG_Y)
            .unwrap();
        assert!((t - 40.0).abs() < 0.01, "{t}");
    }

    fn sky(name: &str) -> SceneSky {
        SceneSky::new(
            Some(PresetRef {
                library: "Sky 1".into(),
                name: name.into(),
                id: None,
            }),
            Sky::default(),
            None,
        )
    }

    #[test]
    fn sky_edits_are_undoable() {
        let mut s = Scene {
            sky: Some(sky("Dawn")),
            ..Scene::default()
        };
        let mut h = History::default();
        h.reset(&s);
        s.sky.as_mut().unwrap().sky.haze_amount = 3.0;
        h.settle(&s);
        s.sky = Some(sky("Dusk"));
        h.settle(&s);
        h.undo(&mut s);
        assert_eq!(s.sky.as_ref().unwrap().name(), "Dawn");
        assert_eq!(s.sky.as_ref().unwrap().sky.haze_amount, 3.0);
        h.undo(&mut s);
        assert_eq!(
            s.sky.as_ref().unwrap().sky.haze_amount,
            Sky::default().haze_amount
        );
        assert!(!h.can_undo());
        h.redo(&mut s);
        h.redo(&mut s);
        assert_eq!(s.sky.as_ref().unwrap().name(), "Dusk");
    }

    #[test]
    fn selection_alone_is_not_a_step_but_is_restored() {
        let mut s = Scene::default();
        let mut h = History::default();
        let a = cube(&mut s);
        cube(&mut s);
        h.reset(&s);
        s.selected = Some(a);
        h.settle(&s);
        assert!(!h.can_undo(), "selecting isn't a step");
        s.get_mut(a).unwrap().position.x = 5.0;
        h.settle(&s);
        s.selected = None;
        h.undo(&mut s);
        assert_eq!(
            s.selected,
            Some(a),
            "undo brings back the selection of that moment"
        );
        assert_eq!(s.get(a).unwrap().position.x, 0.0);
        assert!(!h.can_undo());
    }

    #[test]
    fn an_edit_is_one_step_however_many_frames_it_takes() {
        // Typing "Tree" changes the name four times, but the history only settles once the
        // field lets go of the keyboard.
        let mut s = Scene::default();
        let mut h = History::default();
        let id = cube(&mut s);
        h.settle(&s);
        for (i, typed) in ["T", "Tr", "Tre", "Tree"].iter().enumerate() {
            s.get_mut(id).unwrap().name = (*typed).into();
            let last = i == 3;
            if edit_settled(false, !last) {
                h.settle(&s);
            }
        }
        h.settle(&s);
        h.undo(&mut s);
        assert_eq!(s.objects[0].name, "Cube");
        assert!(edit_settled(false, false));
        assert!(!edit_settled(true, false));
        assert!(!edit_settled(false, true));
    }

    #[test]
    fn amending_history_reaches_every_step_without_adding_one() {
        let mut scene = Scene::default();
        let mut h = History::default();
        h.reset(&scene);
        for name in ["a", "b"] {
            scene.add(Object::new(name, Primitive::Cube.mesh(), 1.0));
            h.settle(&scene);
        }
        h.undo(&mut scene);
        // Something read in later: it must survive undo and redo.
        let amend = |s: &mut Scene| s.objects.iter_mut().for_each(|o| o.locked = true);
        amend(&mut scene);
        h.amend(amend);
        h.settle(&scene);
        h.redo(&mut scene);
        assert_eq!(scene.objects.len(), 2, "redo is still there");
        assert!(scene.objects.iter().all(|o| o.locked));
        h.undo(&mut scene);
        assert!(scene.objects[0].locked);
        h.undo(&mut scene);
        assert!(scene.objects.is_empty() && !h.can_undo());
    }

    #[test]
    fn a_groups_parts_move_copy_and_go_together() {
        let mut s = Scene::default();
        let loose = s.add(Object::new("floor", Primitive::Cube.mesh(), 1.0));
        let mut a = Object::new("leg", Primitive::Cube.mesh(), 1.0);
        a.position = Vec3::new(9.0, 1.0, 0.0);
        let mut b = a.clone();
        b.position.x = 11.0;
        let first = s.add_group("Table", vec![a, b]).unwrap();
        assert_eq!(s.members(first).len(), 2);
        assert_eq!(s.layers(), [loose, first]);
        assert_eq!(s.pivot(first), Some(Vec3::new(10.0, 0.0, 0.0)));

        s.translate(first, Vec3::Z);
        s.turn(first, 90.0);
        let p: Vec<Vec3> = s
            .members(first)
            .iter()
            .map(|&m| s.get(m).unwrap().position)
            .collect();
        assert!((p[0] - Vec3::new(10.0, 1.0, 2.0)).length() < 1e-4, "{p:?}");
        assert!((p[1] - Vec3::new(10.0, 1.0, 0.0)).length() < 1e-4, "{p:?}");
        s.resize(first, 2.0);
        assert_eq!(
            s.group_bounds(first).unwrap().0.y,
            0.0,
            "stays on the ground"
        );
        s.resize(first, -1.0);

        let copy = s.duplicate(first).unwrap();
        assert_eq!(s.get(copy).unwrap().group.as_ref().unwrap().name, "Table 2");
        assert_eq!(s.layers().len(), 3);
        s.move_layer(2, 0);
        assert_eq!(s.layers(), [copy, loose, first], "the whole group moved");
        assert_eq!(s.members(copy).len(), 2);

        s.delete(copy);
        assert_eq!(s.objects.len(), 3);
        s.ungroup(first);
        assert_eq!(s.layers().len(), 3);
        // One part doesn't make a group.
        let one = s.add_group(
            "Ball",
            vec![Object::new("x", Primitive::Sphere.mesh(), 1.0)],
        );
        assert_eq!(s.get(one.unwrap()).unwrap().group, None);
        assert_eq!(s.get(one.unwrap()).unwrap().name, "Ball");
    }

    #[test]
    fn history_is_capped() {
        let mut s = Scene::default();
        let mut h = History::default();
        let id = cube(&mut s);
        for i in 0..(History::LIMIT + 50) {
            s.get_mut(id).unwrap().position.x = i as f32 + 1.0;
            h.settle(&s);
        }
        let mut n = 0;
        while h.can_undo() {
            h.undo(&mut s);
            n += 1;
        }
        assert_eq!(n, History::LIMIT);
    }

    #[test]
    fn skies_default_their_sun_and_name() {
        let s = SceneSky::new(None, Sky::default(), None);
        assert_eq!(s.name(), "Custom sky");
        assert_eq!(s.sun, default_sun());
        let zero = SunLight {
            direction: [0.0; 3],
            ..default_sun()
        };
        assert_eq!(
            SceneSky::new(None, Sky::default(), Some(zero)).sun,
            default_sun()
        );
        assert!((s.sun_dir().length() - 1.0).abs() < 1e-5);
        assert_eq!(sky("Dawn").name(), "Dawn");
    }

    #[test]
    fn the_suns_direction_is_turned_out_of_bryces_frame() {
        let mut sun = default_sun();
        sun.direction = [0.0, 0.6, 0.8];
        let sky = SceneSky::new(None, Sky::default(), Some(sun));
        assert!((sky.sun_dir() - Vec3::new(0.0, 0.6, -0.8)).length() < 1e-5);
    }

    #[test]
    fn history_forgets_old_terrains_before_they_fill_memory() {
        let mut scene = Scene::default();
        let mut t = Terrain::flat(1024);
        let id = scene.add(Object::new("t", t.mesh(), 1.0));
        let mut history = History::default();
        history.reset(&scene);
        for i in 1..6 {
            t.heights[0] = i;
            scene.selected = Some(id);
            let o = scene.selected_object_mut().unwrap();
            o.mesh = t.mesh();
            o.source = Source::Terrain(Arc::new(t.clone()));
            history.settle(&scene);
        }
        let mut steps = 0;
        while history.can_undo() {
            history.undo(&mut scene);
            steps += 1;
        }
        assert!((1..5).contains(&steps), "{steps}");
    }

    #[test]
    fn giving_an_object_heights_makes_it_a_terrain() {
        let mut o = Object::new("t", Primitive::Cube.mesh(), 1.0);
        let t = Arc::new(Terrain::random(8, 1));
        o.set_terrain(t.clone());
        assert_eq!(o.source, Source::Terrain(t.clone()));
        assert_eq!(o.mesh.positions, t.mesh().positions);
    }
    #[test]
    fn the_undo_limit_can_be_chosen_and_outlasts_a_new_document() {
        let mut scene = Scene::default();
        let mut history = History::default();
        history.reset(&scene);
        history.set_limit(2);
        history.reset(&scene);
        for _ in 0..5 {
            scene.add(Object::new("a", Primitive::Cube.mesh(), 1.0));
            history.settle(&scene);
        }
        let steps = |h: &mut History, s: &mut Scene| {
            let mut n = 0;
            while h.can_undo() {
                h.undo(s);
                n += 1;
            }
            n
        };
        assert_eq!(steps(&mut history, &mut scene), 2);
        assert_eq!(scene.objects.len(), 3);
    }
}
