//! The editable scene: objects placed under the current sky.

use std::sync::Arc;

use glam::{EulerRot, Mat4, Quat, Vec3};

use crate::mesh::{Mesh, Primitive};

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
}

#[derive(Clone)]
pub struct Object {
    /// Permanent identity within the scene (0 until the scene assigns one). Survives reordering,
    /// renaming and save/load; future animation tracks and links refer to objects by it.
    pub id: u64,
    pub source: Source,
    pub name: String,
    pub mesh: Arc<Mesh>,
    pub position: Vec3,
    /// Euler angles in degrees, applied Y, then X, then Z.
    pub rotation: Vec3,
    pub scale: Vec3,
    pub color: [f32; 3],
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
            && self.color == o.color
            && self.visible == o.visible
            && self.locked == o.locked
    }
}

impl Object {
    pub fn new(name: impl Into<String>, mesh: Arc<Mesh>, size: f32) -> Self {
        let mut o = Self {
            id: 0,
            source: Source::Embedded,
            name: name.into(),
            mesh,
            position: Vec3::ZERO,
            rotation: Vec3::ZERO,
            scale: Vec3::splat(size),
            color: [1.0; 3],
            visible: true,
            locked: false,
        };
        o.drop_to_ground();
        o
    }

    pub fn matrix(&self) -> Mat4 {
        let r = self.rotation.map(f32::to_radians);
        Mat4::from_scale_rotation_translation(
            self.scale,
            Quat::from_euler(EulerRot::YXZ, r.y, r.x, r.z),
            self.position,
        )
    }

    /// World-space bounding box (of the transformed local box corners).
    pub fn bounds(&self) -> (Vec3, Vec3) {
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

#[derive(Clone, Default, PartialEq)]
pub struct Scene {
    pub objects: Vec<Object>,
    pub selected: Option<usize>,
    /// The highest object id handed out so far.
    next_id: u64,
}

impl Scene {
    /// A scene holding already-identified objects (a loaded project). Missing or clashing ids
    /// are reassigned.
    pub fn with_objects(objects: Vec<Object>) -> Self {
        let mut s = Self::default();
        for mut o in objects {
            if o.id == 0 || s.objects.iter().any(|x| x.id == o.id) {
                o.id = 0;
            }
            s.next_id = s.next_id.max(o.id);
            s.objects.push(o);
        }
        for i in 0..s.objects.len() {
            if s.objects[i].id == 0 {
                s.next_id += 1;
                s.objects[i].id = s.next_id;
            }
        }
        s
    }

    pub fn add(&mut self, mut o: Object) {
        self.next_id += 1;
        o.id = self.next_id;
        // Give it a unique name, like Bryce's "Sphere 2".
        let base = o.name.clone();
        let mut n = 1;
        while self.objects.iter().any(|x| x.name == o.name) {
            n += 1;
            o.name = format!("{base} {n}");
        }
        self.objects.push(o);
        self.selected = Some(self.objects.len() - 1);
    }

    pub fn pick(&self, origin: Vec3, dir: Vec3) -> Option<(usize, f32)> {
        self.objects
            .iter()
            .enumerate()
            .filter(|(_, o)| o.visible && !o.locked)
            .filter_map(|(i, o)| o.raycast(origin, dir).map(|t| (i, t)))
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    pub fn delete(&mut self, i: usize) {
        if i >= self.objects.len() || self.objects[i].locked {
            return;
        }
        self.objects.remove(i);
        self.selected = match self.selected {
            Some(s) if s == i => None,
            Some(s) if s > i => Some(s - 1),
            s => s,
        };
    }

    pub fn delete_selected(&mut self) {
        if let Some(i) = self.selected {
            self.delete(i);
        }
    }

    pub fn duplicate(&mut self, i: usize) {
        if let Some(mut o) = self.objects.get(i).cloned() {
            let (lo, hi) = o.bounds();
            o.position.x += (hi.x - lo.x) * 1.1;
            o.locked = false;
            o.id = 0;
            // Strip a trailing copy number so "Sphere 2" duplicates as "Sphere 3", not "Sphere 2 2".
            if let Some((base, n)) = o.name.rsplit_once(' ')
                && n.parse::<u32>().is_ok()
            {
                o.name = base.to_owned();
            }
            self.add(o);
        }
    }

    pub fn duplicate_selected(&mut self) {
        if let Some(i) = self.selected {
            self.duplicate(i);
        }
    }

    /// Moves the layer at `from` so it ends up at index `to` (clamped), keeping the selection on
    /// the same objects.
    pub fn move_layer(&mut self, from: usize, to: usize) {
        if from >= self.objects.len() {
            return;
        }
        let to = to.min(self.objects.len() - 1);
        let o = self.objects.remove(from);
        self.objects.insert(to, o);
        self.selected = self.selected.map(|s| {
            if s == from {
                to
            } else if from < s && s <= to {
                s - 1
            } else if to <= s && s < from {
                s + 1
            } else {
                s
            }
        });
    }
}

/// Snapshot undo: commits whenever the scene settles into a new state.
#[derive(Default)]
pub struct History {
    undo: Vec<Scene>,
    redo: Vec<Scene>,
    committed: Scene,
}

impl History {
    /// Call once per frame when no drag is in progress.
    pub fn settle(&mut self, scene: &Scene) {
        // Selection changes alone aren't undoable.
        if scene.objects != self.committed.objects {
            self.undo
                .push(std::mem::replace(&mut self.committed, scene.clone()));
            self.redo.clear();
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
        } else {
            self.committed.selected = scene.selected;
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

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mesh::Primitive;

    fn names(s: &Scene) -> Vec<&str> {
        s.objects.iter().map(|o| o.name.as_str()).collect()
    }

    #[test]
    fn layer_order_and_selection() {
        let mut s = Scene::default();
        for _ in 0..4 {
            s.add(Object::new("Cube", Primitive::Cube.mesh(), 1.0));
        }
        assert_eq!(names(&s), ["Cube", "Cube 2", "Cube 3", "Cube 4"]);
        s.selected = Some(1);
        s.move_layer(1, 3);
        assert_eq!(names(&s), ["Cube", "Cube 3", "Cube 4", "Cube 2"]);
        assert_eq!(s.selected, Some(3), "selection follows the moved layer");
        s.move_layer(0, 2);
        assert_eq!(names(&s), ["Cube 3", "Cube 4", "Cube", "Cube 2"]);
        assert_eq!(s.selected, Some(3), "unaffected selection stays put");
        s.move_layer(3, 0);
        assert_eq!(s.selected, Some(0));
        s.selected = Some(2);
        s.move_layer(3, 1);
        assert_eq!(names(&s), ["Cube 2", "Cube", "Cube 3", "Cube 4"]);
        assert_eq!(
            s.selected,
            Some(3),
            "selection pushed down by an insert above it"
        );
        s.delete(0);
        assert_eq!(s.selected, Some(2), "selection shifts up past a delete");
        s.duplicate(2);
        // "Cube 4" duplicates under the base name; "Cube 2" was freed by the delete.
        assert_eq!(s.objects.last().unwrap().name, "Cube 2");
    }

    #[test]
    fn ids_are_permanent_and_unique() {
        let mut s = Scene::default();
        s.add(Object::new("Cube", Primitive::Cube.mesh(), 1.0));
        s.add(Object::new("Cube", Primitive::Cube.mesh(), 1.0));
        s.duplicate(0);
        let ids: Vec<u64> = s.objects.iter().map(|o| o.id).collect();
        assert_eq!(ids, [1, 2, 3]);
        s.move_layer(2, 0);
        s.delete(1);
        assert_eq!(s.objects.iter().map(|o| o.id).collect::<Vec<_>>(), [3, 2]);
        s.add(Object::new("Cube", Primitive::Cube.mesh(), 1.0));
        assert_eq!(s.objects[2].id, 4, "ids are never reused");

        // Loading keeps ids, fixes clashes and zeros, and continues numbering after the highest.
        let mut objs = s.objects.clone();
        objs[1].id = 3;
        objs.push(Object::new("New", Primitive::Cube.mesh(), 1.0));
        let mut l = Scene::with_objects(objs);
        assert_eq!(
            l.objects.iter().map(|o| o.id).collect::<Vec<_>>(),
            [3, 5, 4, 6]
        );
        l.add(Object::new("Cube", Primitive::Cube.mesh(), 1.0));
        assert_eq!(l.objects[4].id, 7);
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
        s.add(Object::new("Sphere", Primitive::Sphere.mesh(), 5.0));
        assert_eq!(s.objects[1].name, "Sphere 2");
        s.objects[1].position.x = 20.0;
        h.settle(&s);
        let hit = s.pick(Vec3::new(20.0, 50.0, 0.0), Vec3::NEG_Y).unwrap();
        assert_eq!(hit.0, 1);
        assert!((hit.1 - 40.0).abs() < 0.1, "t in world units: {}", hit.1);
        h.undo(&mut s);
        assert_eq!(s.objects.len(), 1);
        h.redo(&mut s);
        // Locked layers ignore picks and deletes.
        s.objects[1].locked = true;
        assert_eq!(s.pick(Vec3::new(20.0, 50.0, 0.0), Vec3::NEG_Y), None);
        s.delete(1);
        assert_eq!(s.objects.len(), 2);
        s.objects[1].locked = false;
        h.settle(&s);
        h.undo(&mut s);
        h.redo(&mut s);
        assert_eq!(s.objects.len(), 2);
        // Straight through a pole vertex.
        let t = s.objects[0]
            .raycast(Vec3::new(0.0, 50.0, 0.0), Vec3::NEG_Y)
            .unwrap();
        assert!((t - 40.0).abs() < 0.01, "{t}");
    }
}
