//! Procedural textures in the viewport. Each textured object's material texture is baked, on a
//! background thread, into a small colour volume spanning the object's bounds; the renderer
//! samples it at each surface point. The colour comes from the texture's colour output and the
//! alpha from its value.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use eframe::egui;
use glam::Vec3;

use vybe_core::scene::{DEFAULT_OBJECT_SCALE, ObjectId, Scene};
use vybe_materials::{Env, Tables, TextureEval};

use crate::library::MaterialLibrary;
use crate::task::{Status, Task};

/// Texels along each side of a baked volume.
pub const VOLUME_SIZE: u32 = 64;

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
fn is_world_mapping(mapping: u32) -> bool {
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

/// A baked texture: `size³` RGBA texels (x fastest, then y, then z) over a box in the object's
/// own coordinates.
pub struct Volume {
    /// Unique per bake, so the renderer can cache the GPU copy.
    pub id: u64,
    pub size: u32,
    pub rgba: Vec<u8>,
    pub min: Vec3,
    pub extent: Vec3,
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

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Bakes `eval` over the box `min..max`. Returns `None` if `keep_going` says to stop.
pub fn bake(
    eval: &TextureEval,
    tables: &Tables,
    (min, max): (Vec3, Vec3),
    space: &MappingSpace,
    size: u32,
    keep_going: impl Fn() -> bool,
) -> Option<Volume> {
    // Pad the box by half a texel so the surface sits inside the outermost texel centres.
    let extent = (max - min).max(Vec3::splat(1e-4));
    let n = size.max(1) as usize;
    let scale = eval.texture().scale;
    let mut rgba = Vec::with_capacity(n * n * n * 4);
    for z in 0..n {
        if !keep_going() {
            return None;
        }
        for y in 0..n {
            for x in 0..n {
                let t = (Vec3::new(x as f32, y as f32, z as f32) + 0.5) / n as f32;
                let p = min + t * extent;
                let env = Env {
                    altitude: f64::from(t.y),
                    // The surface's slope and facing aren't known inside a volume.
                    slope: 0.5,
                    orientation: 0.5,
                };
                let s = eval.sample(tables, texture_point(p, space, scale), &env);
                let alpha = (s.value.clamp(0.0, 1.0) * 255.0).round() as u8;
                rgba.extend_from_slice(&[s.color[0], s.color[1], s.color[2], alpha]);
            }
        }
    }
    Some(Volume {
        id: NEXT_ID.fetch_add(1, Ordering::Relaxed),
        size: n as u32,
        rgba,
        min,
        extent,
    })
}

/// What a bake is for: the mesh (its bounds), the texture (preset and resource id) and, for
/// world mappings, the object's size.
#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    mesh: u64,
    library: String,
    preset: String,
    texture: u32,
    size: [i32; 3],
}

/// Steps per doubling of an object's size between rebakes of a world-mapped texture.
const SIZE_STEPS_PER_DOUBLING: f32 = 8.0;

/// The object's scale in rebake steps (log scale, so a resize rebakes every ~9%).
fn size_key(scale: Vec3) -> [i32; 3] {
    scale
        .abs()
        .max(Vec3::splat(1e-6))
        .to_array()
        .map(|v| (v.log2() * SIZE_STEPS_PER_DOUBLING).round() as i32)
}

/// The viewport's baked textures: started on demand, kept while some object uses them.
pub struct TextureBakes {
    tables: Arc<Tables>,
    ready: HashMap<Key, Option<Arc<Volume>>>,
    pending: HashMap<Key, Task<Option<Volume>>>,
    /// Each visible textured object's volume, refreshed by [`TextureBakes::update`].
    current: HashMap<ObjectId, Arc<Volume>>,
}

impl Default for TextureBakes {
    fn default() -> Self {
        Self::new(Tables::fallback())
    }
}

impl TextureBakes {
    pub fn new(tables: Tables) -> Self {
        Self {
            tables: Arc::new(tables),
            ready: HashMap::new(),
            pending: HashMap::new(),
            current: HashMap::new(),
        }
    }

    /// The volume to draw on `object`, once baked.
    pub fn volume(&self, object: ObjectId) -> Option<&Arc<Volume>> {
        self.current.get(&object)
    }

    /// Collects finished bakes, starts the ones the scene needs, drops the ones nobody uses.
    /// With `wait`, bakes run to completion before returning (for exporting an image).
    pub fn update(
        &mut self,
        ctx: &egui::Context,
        scene: &Scene,
        materials: &[MaterialLibrary],
        wait: bool,
    ) {
        self.pending.retain(|key, task| match task.poll() {
            Status::Running => true,
            Status::Sent(v) => {
                self.ready.insert(key.clone(), v.map(Arc::new));
                false
            }
            Status::Ended => {
                self.ready.entry(key.clone()).or_insert(None);
                false
            }
        });
        let mut used = HashSet::new();
        self.current.clear();
        for o in scene.objects.iter().filter(|o| o.visible) {
            let (Some(preset), Some(usage)) = (&o.material.preset, o.material.texture_use()) else {
                continue;
            };
            let texture = || {
                crate::library::find_preset(materials, &preset.library, &preset.name)
                    .and_then(|(l, i)| materials[l].presets[i].texture(usage.texture))
            };
            let world = texture().is_some_and(|t| is_world_mapping(t.mapping));
            let key = Key {
                mesh: o.mesh.id,
                library: preset.library.clone(),
                preset: preset.name.clone(),
                texture: usage.texture,
                size: if world { size_key(o.scale) } else { [0; 3] },
            };
            used.insert(key.clone());
            if let Some(v) = self.ready.get(&key) {
                if let Some(v) = v {
                    self.current.insert(o.id, v.clone());
                }
                continue;
            }
            if self.pending.contains_key(&key) {
                if !wait {
                    continue;
                }
                // Waiting: bake it here instead (dropping the task stops the background one).
                self.pending.remove(&key);
            }
            let Some(texture) = texture().cloned() else {
                self.ready.insert(key, None);
                continue;
            };
            let eval = TextureEval::new(&texture);
            let tables = self.tables.clone();
            let b = bounds(&o.mesh.positions);
            let space = MappingSpace::new(texture.mapping, b, o.scale);
            if wait {
                let v = bake(&eval, &tables, b, &space, VOLUME_SIZE, || true).map(Arc::new);
                if let Some(v) = &v {
                    self.current.insert(o.id, v.clone());
                }
                self.ready.insert(key, v);
                continue;
            }
            let task = Task::spawn(ctx, move |sink| {
                let v = bake(&eval, &tables, b, &space, VOLUME_SIZE, || sink.alive());
                sink.send(v);
            });
            self.pending.insert(key, task);
        }
        self.ready.retain(|k, _| used.contains(k));
        self.pending.retain(|k, _| used.contains(k));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vybe_formats::texture::{ColorMap, Component, Noise, OUT_ALPHA, OUT_COLOR, Texture};

    fn texture() -> Texture {
        Texture {
            outputs: OUT_COLOR | OUT_ALPHA,
            scale: [1.0; 3],
            components: vec![Component {
                outputs: OUT_COLOR | OUT_ALPHA,
                noise: Noise {
                    kernel: 6,
                    dims: 2,
                    mode: 0,
                    detail: 0,
                },
                scales: [40.0; 3],
                map: ColorMap {
                    mode: 5,
                    word: 0,
                    colors: [[0, 0, 0], [255, 255, 255], [0; 3]],
                },
                stored_matrix: [f64::NAN; 9],
                ..Default::default()
            }],
            finish: 6,
            ..Default::default()
        }
    }

    #[test]
    fn the_scene_gets_volumes_for_its_textured_objects() {
        use vybe_core::material::ObjectMaterial;
        use vybe_core::mesh::Primitive;
        use vybe_core::scene::Object;
        use vybe_formats::material::{Material, MaterialPreset, Source, TextureRef};

        let mut m = Material::default();
        m.diffuse_color.source = Source::Column(0);
        m.diffuse_color.textures[0] = Some(TextureRef::Procedural(7));
        let preset = MaterialPreset {
            id: 1,
            name: "Stripes".into(),
            material: m,
            preview: None,
            textures: vec![(7, texture())],
        };
        let libs = vec![MaterialLibrary {
            name: "Lib".into(),
            presets: vec![preset.clone()],
        }];
        let mut scene = Scene::default();
        let mut textured = Object::new("Ball", Primitive::Sphere.mesh(), 1.0);
        textured.material = ObjectMaterial::from_preset("Lib", &preset);
        let plain = Object::new("Box", Primitive::Cube.mesh(), 1.0);
        let mut hidden = textured.clone();
        hidden.visible = false;
        let ids = [scene.add(textured), scene.add(plain)];
        let ctx = egui::Context::default();
        let mut bakes = TextureBakes::new(Tables::fallback());
        bakes.update(&ctx, &scene, &libs, true);
        let v = bakes
            .volume(ids[0])
            .expect("baked on the spot when waiting");
        assert_eq!(v.size, VOLUME_SIZE);
        assert!(bakes.volume(ids[1]).is_none());
        // Same mesh and texture: the bake is reused, not repeated.
        let id = v.id;
        bakes.update(&ctx, &scene, &libs, true);
        assert_eq!(bakes.volume(ids[0]).unwrap().id, id);
        // A preset the library doesn't have (or a hidden object) gets nothing. (Reloading the
        // library makes a new TextureBakes, so old bakes never outlive their library.)
        let mut other = TextureBakes::new(Tables::fallback());
        other.update(&ctx, &scene, &[], true);
        assert!(other.volume(ids[0]).is_none());
        scene.objects.clear();
        scene.objects.push(hidden);
        bakes.update(&ctx, &scene, &libs, true);
        assert!(bakes.current.is_empty() && bakes.ready.is_empty());
    }

    #[test]
    fn world_mapped_textures_rebake_on_resize_not_on_move() {
        use vybe_core::material::ObjectMaterial;
        use vybe_core::mesh::Primitive;
        use vybe_core::scene::Object;
        use vybe_formats::material::{Material, MaterialPreset, Source, TextureRef};

        let mut m = Material::default();
        m.diffuse_color.source = Source::Column(0);
        m.diffuse_color.textures[0] = Some(TextureRef::Procedural(7));
        let preset = MaterialPreset {
            id: 1,
            name: "World".into(),
            material: m,
            preview: None,
            textures: vec![(
                7,
                Texture {
                    mapping: 1,
                    ..texture()
                },
            )],
        };
        let libs = vec![MaterialLibrary {
            name: "Lib".into(),
            presets: vec![preset.clone()],
        }];
        let mut scene = Scene::default();
        let mut o = Object::new("Ball", Primitive::Sphere.mesh(), 1.0);
        o.material = ObjectMaterial::from_preset("Lib", &preset);
        let id = scene.add(o);
        let ctx = egui::Context::default();
        let mut bakes = TextureBakes::new(Tables::fallback());
        let mut bake_id = |scene: &Scene| {
            bakes.update(&ctx, scene, &libs, true);
            bakes.volume(id).unwrap().id
        };
        let first = bake_id(&scene);
        fn obj(s: &mut Scene, id: ObjectId) -> &mut Object {
            s.objects.iter_mut().find(|o| o.id == id).unwrap()
        }
        obj(&mut scene, id).position += Vec3::X * 5.0;
        assert_eq!(bake_id(&scene), first, "moving keeps the bake");
        obj(&mut scene, id).scale *= 2.0;
        assert_ne!(bake_id(&scene), first, "resizing rebakes");
    }

    #[test]
    fn background_bakes_arrive() {
        use vybe_core::material::ObjectMaterial;
        use vybe_core::mesh::Primitive;
        use vybe_core::scene::Object;
        use vybe_formats::material::{Material, MaterialPreset, Source, TextureRef};

        let mut m = Material::default();
        m.transparency.source = Source::Column(0);
        m.transparency.textures[0] = Some(TextureRef::Procedural(3));
        let preset = MaterialPreset {
            id: 1,
            name: "Clouds".into(),
            material: m,
            preview: None,
            textures: vec![(3, texture())],
        };
        let libs = vec![MaterialLibrary {
            name: "Lib".into(),
            presets: vec![preset.clone()],
        }];
        let mut scene = Scene::default();
        let mut o = Object::new("Plane", Primitive::Cube.mesh(), 1.0);
        o.material = ObjectMaterial::from_preset("Lib", &preset);
        let id = scene.add(o);
        let ctx = egui::Context::default();
        let mut bakes = TextureBakes::new(Tables::fallback());
        let start = std::time::Instant::now();
        while bakes.volume(id).is_none() && start.elapsed().as_secs() < 60 {
            bakes.update(&ctx, &scene, &libs, false);
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(bakes.volume(id).is_some(), "the background bake finished");
    }

    /// Exporting while a background bake is still running waits for it (it used to skip it).
    #[test]
    fn waiting_finishes_a_running_bake() {
        use vybe_core::material::ObjectMaterial;
        use vybe_core::mesh::Primitive;
        use vybe_core::scene::Object;
        use vybe_formats::material::{Material, MaterialPreset, Source, TextureRef};

        let mut m = Material::default();
        m.diffuse_color.source = Source::Column(0);
        m.diffuse_color.textures[0] = Some(TextureRef::Procedural(3));
        let preset = MaterialPreset {
            id: 1,
            name: "Slow".into(),
            material: m,
            preview: None,
            textures: vec![(3, texture())],
        };
        let libs = vec![MaterialLibrary {
            name: "Lib".into(),
            presets: vec![preset.clone()],
        }];
        let mut scene = Scene::default();
        let mut o = Object::new("Ball", Primitive::Sphere.mesh(), 1.0);
        o.material = ObjectMaterial::from_preset("Lib", &preset);
        let id = scene.add(o);
        let ctx = egui::Context::default();
        let mut bakes = TextureBakes::new(Tables::fallback());
        bakes.update(&ctx, &scene, &libs, false);
        assert!(!bakes.pending.is_empty(), "started in the background");
        bakes.update(&ctx, &scene, &libs, true);
        assert!(bakes.volume(id).is_some(), "finished before returning");
        assert!(bakes.pending.is_empty());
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

    #[test]
    fn world_bakes_follow_resizes_in_steps() {
        assert_eq!(size_key(Vec3::ONE), [0; 3]);
        assert_eq!(
            size_key(Vec3::splat(2.0))[0],
            SIZE_STEPS_PER_DOUBLING as i32
        );
        assert_eq!(size_key(Vec3::splat(10.0)), size_key(Vec3::splat(10.2)));
        assert_ne!(size_key(Vec3::splat(10.0)), size_key(Vec3::splat(11.0)));
        assert_eq!(size_key(Vec3::splat(-2.0)), size_key(Vec3::splat(2.0)));
        assert_eq!(size_key(Vec3::ZERO), size_key(Vec3::splat(1e-6)));
    }

    #[test]
    fn a_bake_fills_the_volume() {
        let eval = TextureEval::new(&texture());
        let t = Tables::fallback();
        let space = MappingSpace::new(0, (Vec3::ZERO, Vec3::ONE), Vec3::ONE);
        let v = bake(&eval, &t, (Vec3::ZERO, Vec3::ONE), &space, 8, || true).unwrap();
        assert_eq!(v.rgba.len(), 8 * 8 * 8 * 4);
        assert_eq!((v.min, v.extent), (Vec3::ZERO, Vec3::ONE));
        // Grey levels from the 2-colour map, alpha from the same value.
        let texels: Vec<_> = v.rgba.chunks(4).collect();
        assert!(texels.iter().all(|c| c[0] == c[1] && c[1] == c[2]));
        assert!(
            texels.iter().any(|c| c[0] != texels[0][0]),
            "a pattern, not a flat colour"
        );
        let w = bake(&eval, &t, (Vec3::ZERO, Vec3::ONE), &space, 8, || true).unwrap();
        assert_ne!(v.id, w.id);
        assert!(bake(&eval, &t, (Vec3::ZERO, Vec3::ONE), &space, 8, || false).is_none());
    }
}
