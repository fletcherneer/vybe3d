//! The editable scene: objects placed under a sky, plus the undo history over it.

use std::sync::Arc;

use glam::{EulerRot, Mat3, Mat4, Quat, Vec3};
use vybe_formats::Rgb;
use vybe_formats::sky::{Sky, SkyPreset, SunLight};

use crate::material::ObjectMaterial;
use crate::mesh::{Mesh, Primitive};
use crate::plane::{PlaneKind, plane_mesh};
use crate::project::PresetRef;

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
}

impl SceneSky {
    pub fn from_preset(library: &str, p: &SkyPreset) -> Self {
        Self::new(
            Some(PresetRef {
                library: library.into(),
                name: p.name.clone(),
                id: Some(p.id),
            }),
            p.sky.clone(),
            p.sun.clone(),
        )
    }

    /// A sky with `sun`, or a default sun when it's missing or has no direction.
    pub fn new(preset: Option<PresetRef>, sky: Sky, sun: Option<SunLight>) -> Self {
        let sun = sun
            .filter(|s| s.direction.iter().any(|v| *v != 0.0))
            .unwrap_or_else(default_sun);
        Self { preset, sky, sun }
    }

    /// The preset's name, or "Custom sky".
    pub fn name(&self) -> &str {
        self.preset
            .as_ref()
            .map_or("Custom sky", |p| p.name.as_str())
    }

    /// Unit vector towards the sun.
    pub fn sun_dir(&self) -> Vec3 {
        let d = self.sun.direction;
        Vec3::new(d[0] as f32, d[1] as f32, d[2] as f32).normalize_or(Vec3::Y)
    }
}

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
        direction: [-0.5, 0.5, -0.7],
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
    }
}

impl Object {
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
                pictures: Vec::new(),
            },
            visible: true,
            locked: false,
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
            s.next_id = s.next_id.max(o.id.0);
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

    /// Removes the object unless it's locked.
    pub fn delete(&mut self, id: ObjectId) {
        let Some(i) = self.index_of(id) else { return };
        if self.objects[i].locked {
            return;
        }
        self.objects.remove(i);
        if self.selected == Some(id) {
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

    /// Moves the layer at `from` so it ends up at index `to` (clamped).
    pub fn move_layer(&mut self, from: usize, to: usize) {
        if from >= self.objects.len() {
            return;
        }
        let to = to.min(self.objects.len() - 1);
        let o = self.objects.remove(from);
        self.objects.insert(to, o);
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

/// Snapshot undo. Each time the scene settles into new content, the previous content becomes
/// an undo step. Meshes are shared, so a snapshot costs only the objects' own fields.
#[derive(Default)]
pub struct History {
    undo: Vec<Scene>,
    redo: Vec<Scene>,
    committed: Scene,
}

impl History {
    const LIMIT: usize = 200;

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
        if self.undo.len() > Self::LIMIT {
            self.undo.remove(0);
        }
    }

    /// Starts a fresh history at `scene` (after New or Open).
    pub fn reset(&mut self, scene: &Scene) {
        *self = Self {
            committed: scene.clone(),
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
}
