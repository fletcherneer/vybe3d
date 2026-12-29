//! Procedural textures in the viewport. Each textured object's material texture is baked, on a
//! background thread, into a small colour volume spanning the object's bounds; the renderer
//! samples it at each surface point. The colour comes from the texture's colour output and the
//! alpha from its value.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use eframe::egui;
use glam::{Mat4, Vec3};

use vybe_core::scene::{ObjectId, Scene};
use vybe_materials::{Env, Tables, TextureEval};
use vybe_render::mapping::{MappingSpace, bounds, is_world_mapping, texture_point};

use crate::library::MaterialLibrary;
use crate::task::{Status, Task};

/// Texels along each side of a baked volume.
pub const VOLUME_SIZE: u32 = 64;

/// An infinite plane's texture is baked over a square tile this many world units wide, which
/// the viewport repeats (mirrored, so the tiles meet without a seam) across the plane.
pub const PLANE_TILE: f32 = 120.0;

/// Bryce's World Space mapping mode, which textures on infinite planes use.
const WORLD_MAPPING: u32 = 1;

/// Where a bake samples its texture.
struct Region {
    /// The box, in the object's own space.
    bounds: (Vec3, Vec3),
    space: MappingSpace,
    /// Takes the box's points to the ones `space` wants: the object's placement for world
    /// mappings, nothing otherwise.
    placement: Mat4,
    /// Repeats beyond its box.
    tiled: bool,
}

/// The region an object's texture is baked over: the object's own bounds, or one tile for an
/// infinite plane.
fn bake_region(o: &vybe_core::scene::Object, mapping: u32) -> Region {
    if o.is_infinite() {
        // From the plane upwards only: some patterns (checkers) invert across height 0, and
        // sampling both sides would average them away.
        let texel = PLANE_TILE / VOLUME_SIZE as f32;
        let b = (Vec3::ZERO, Vec3::new(PLANE_TILE, texel, PLANE_TILE));
        return Region {
            bounds: b,
            space: MappingSpace::new(WORLD_MAPPING, b),
            placement: o.matrix(),
            tiled: true,
        };
    }
    let b = bounds(&o.mesh.positions);
    Region {
        bounds: b,
        space: MappingSpace::new(mapping, b),
        placement: if is_world_mapping(mapping) {
            o.matrix()
        } else {
            Mat4::IDENTITY
        },
        tiled: false,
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
    /// Repeats beyond its box (an infinite plane's tile) instead of stopping at the edge.
    pub tiled: bool,
}

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Bakes `eval` over the region. Returns `None` if `keep_going` says to stop.
fn bake(
    eval: &TextureEval,
    tables: &Tables,
    region: &Region,
    size: u32,
    keep_going: impl Fn() -> bool,
) -> Option<Volume> {
    // Pad the box by half a texel so the surface sits inside the outermost texel centres.
    let (min, max) = region.bounds;
    let extent = (max - min).max(Vec3::splat(1e-4));
    let n = size.max(1) as usize;
    let mut rgba = Vec::with_capacity(n * n * n * 4);
    for z in 0..n {
        if !keep_going() {
            return None;
        }
        for y in 0..n {
            for x in 0..n {
                let t = (Vec3::new(x as f32, y as f32, z as f32) + 0.5) / n as f32;
                let p = region.placement.transform_point3(min + t * extent);
                let env = Env {
                    altitude: f64::from(t.y),
                    // The surface's slope and facing aren't known inside a volume.
                    slope: 0.5,
                    orientation: 0.5,
                    ..Default::default()
                };
                let s = eval.sample(
                    tables,
                    texture_point(p, &region.space, eval.texture()),
                    &env,
                );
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
        tiled: region.tiled,
    })
}

/// What a bake is for: the mesh (its bounds), the texture (preset and resource id) and, for
/// world mappings, where the object is (the matrix's bits).
#[derive(Clone, PartialEq, Eq, Hash)]
struct Key {
    mesh: u64,
    source: TextureSource,
    texture: u32,
    /// The outputs it is evaluated with, which the material's channels can add to.
    outputs: u32,
    placement: [u32; 16],
}

/// Where a texture comes from: a library preset, or the material itself (a scene file's
/// materials carry their textures), told apart by a fingerprint of the texture's settings so a
/// different scene reusing the same resource id doesn't get a stale bake.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum TextureSource {
    Preset(vybe_core::project::PresetRef),
    Own(u64),
}

/// A fingerprint of a texture's settings.
fn fingerprint(t: &vybe_formats::texture::Texture) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    format!("{t:?}").hash(&mut h);
    h.finish()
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

    /// Bryce's noise tables (for the ray tracer too).
    pub fn tables(&self) -> Arc<Tables> {
        self.tables.clone()
    }

    /// The volume to draw on `object`, once baked.
    pub fn volume(&self, object: ObjectId) -> Option<&Arc<Volume>> {
        self.current.get(&object)
    }

    /// How many bakes are done out of how many are wanted, or `None` when nothing is baking.
    pub fn progress(&self) -> Option<(usize, usize)> {
        (!self.pending.is_empty())
            .then(|| (self.ready.len(), self.ready.len() + self.pending.len()))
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
        // What each object showed, to keep showing while a new bake runs (a terrain being
        // painted changes every frame).
        let previous = std::mem::take(&mut self.current);
        for o in scene.objects.iter().filter(|o| o.visible) {
            let Some(usage) = o.material.texture_use() else {
                continue;
            };
            let (source, found) = if let Some(t) = o.material.texture(usage.texture) {
                (TextureSource::Own(fingerprint(t)), Some(t))
            } else if let Some(preset) = &o.material.preset {
                let t = crate::library::find_preset(materials, preset)
                    .and_then(|(l, i)| materials[l].presets[i].texture(usage.texture));
                (TextureSource::Preset(preset.clone()), t)
            } else {
                continue;
            };
            let Some(texture) = found.map(|t| {
                o.material.material.as_read(
                    vybe_formats::material::TextureRef::Procedural(usage.texture),
                    t,
                )
            }) else {
                continue;
            };
            let mapping = texture.mapping;
            let region = bake_region(o, mapping);
            let key = Key {
                mesh: o.mesh.id,
                source,
                texture: usage.texture,
                outputs: texture.outputs,
                placement: region.placement.to_cols_array().map(f32::to_bits),
            };
            used.insert(key.clone());
            if let Some(v) = self.ready.get(&key) {
                if let Some(v) = v {
                    self.current.insert(o.id, v.clone());
                }
                continue;
            }
            if !wait && let Some(v) = previous.get(&o.id) {
                self.current.insert(o.id, v.clone());
            }
            if self.pending.contains_key(&key) {
                if !wait {
                    continue;
                }
                // Waiting: bake it here instead (dropping the task stops the background one).
                self.pending.remove(&key);
            }
            let eval = TextureEval::new(&texture);
            let tables = self.tables.clone();
            if wait {
                let v = bake(&eval, &tables, &region, VOLUME_SIZE, || true).map(Arc::new);
                if let Some(v) = &v {
                    self.current.insert(o.id, v.clone());
                }
                self.ready.insert(key, v);
                continue;
            }
            let task = Task::spawn(ctx, move |sink| {
                sink.send(bake(&eval, &tables, &region, VOLUME_SIZE, || sink.alive()));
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

    #[test]
    fn planes_bake_one_repeating_tile_in_world_space() {
        use vybe_core::mesh::Primitive;
        use vybe_core::plane::PlaneKind;
        use vybe_core::scene::Object;
        let plane = Object::plane(PlaneKind::Cloud);
        let r = bake_region(&plane, 0);
        let (lo, hi) = r.bounds;
        assert!(r.tiled);
        assert_eq!((hi.x - lo.x, hi.z - lo.z), (PLANE_TILE, PLANE_TILE));
        assert!(hi.y - lo.y < PLANE_TILE / 10.0, "thin: the plane is flat");
        assert_eq!(lo.y, 0.0, "nothing below the plane is sampled");
        assert_eq!(r.space, MappingSpace::new(WORLD_MAPPING, (lo, hi)));
        // Other objects bake over their own bounds, in their texture's own mapping.
        let ball = Object::new("Ball", Primitive::Sphere.mesh(), 10.0);
        let r = bake_region(&ball, 0);
        let (lo, hi) = r.bounds;
        assert!(!r.tiled);
        assert!((hi - lo - Vec3::splat(2.0)).length() < 1e-4, "{lo} {hi}");
        assert_eq!(r.space, MappingSpace::new(0, (lo, hi)));
        assert_eq!(r.placement, Mat4::IDENTITY);
        assert_eq!(bake_region(&ball, 1).placement, ball.matrix());
    }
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
            pictures: Vec::new(),
            id: 1,
            name: "Stripes".into(),
            material: m,
            preview: None,
            textures: vec![(7, texture())],
        };
        let libs = vec![MaterialLibrary {
            file: Default::default(),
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
    fn only_world_mapped_textures_rebake_when_the_object_moves() {
        use vybe_core::material::ObjectMaterial;
        use vybe_core::mesh::Primitive;
        use vybe_core::scene::Object;
        use vybe_formats::material::{Material, MaterialPreset, Source, TextureRef};

        let mut m = Material::default();
        m.diffuse_color.source = Source::Column(0);
        m.diffuse_color.textures[0] = Some(TextureRef::Procedural(7));
        let preset = MaterialPreset {
            pictures: Vec::new(),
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
            file: Default::default(),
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
        assert_eq!(bake_id(&scene), first, "nothing changed");
        obj(&mut scene, id).position += Vec3::X * 5.0;
        let moved = bake_id(&scene);
        assert_ne!(moved, first, "the object moved through the pattern");
        obj(&mut scene, id).scale *= 2.0;
        assert_ne!(bake_id(&scene), moved, "resizing rebakes");
        // Object Space goes with the object.
        let mut plain = preset.clone();
        plain.textures[0].1.mapping = 0;
        obj(&mut scene, id).material = ObjectMaterial::from_preset("Lib", &plain);
        let libs = vec![MaterialLibrary {
            file: Default::default(),
            name: "Lib".into(),
            presets: vec![plain],
        }];
        let mut bakes = TextureBakes::new(Tables::fallback());
        bakes.update(&ctx, &scene, &libs, true);
        let still = bakes.volume(id).unwrap().id;
        obj(&mut scene, id).position += Vec3::X * 5.0;
        bakes.update(&ctx, &scene, &libs, true);
        assert_eq!(bakes.volume(id).unwrap().id, still);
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
            pictures: Vec::new(),
            id: 1,
            name: "Clouds".into(),
            material: m,
            preview: None,
            textures: vec![(3, texture())],
        };
        let libs = vec![MaterialLibrary {
            file: Default::default(),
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
            pictures: Vec::new(),
            id: 1,
            name: "Slow".into(),
            material: m,
            preview: None,
            textures: vec![(3, texture())],
        };
        let libs = vec![MaterialLibrary {
            file: Default::default(),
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

    /// A world-mapped bake of a moved object reads the pattern where the object now is.
    #[test]
    fn a_placed_bake_samples_where_the_object_is() {
        let eval = TextureEval::new(&texture());
        let t = Tables::fallback();
        let unit = (Vec3::ZERO, Vec3::ONE);
        let shift = Vec3::new(30.0, 0.0, -7.0);
        let region = |bounds, placement| Region {
            bounds,
            space: MappingSpace::new(1, unit),
            placement,
            tiled: false,
        };
        let go = |r: Region| bake(&eval, &t, &r, 8, || true).unwrap().rgba;
        let moved = go(region(unit, Mat4::from_translation(shift)));
        let there = go(region((shift, shift + Vec3::ONE), Mat4::IDENTITY));
        assert_eq!(moved, there);
        assert_ne!(moved, go(region(unit, Mat4::IDENTITY)));
    }

    #[test]
    fn a_bake_fills_the_volume() {
        let eval = TextureEval::new(&texture());
        let t = Tables::fallback();
        let region = Region {
            bounds: (Vec3::ZERO, Vec3::ONE),
            space: MappingSpace::new(0, (Vec3::ZERO, Vec3::ONE)),
            placement: Mat4::IDENTITY,
            tiled: false,
        };
        let v = bake(&eval, &t, &region, 8, || true).unwrap();
        assert_eq!(v.rgba.len(), 8 * 8 * 8 * 4);
        assert_eq!((v.min, v.extent), (Vec3::ZERO, Vec3::ONE));
        // Grey levels from the 2-colour map, alpha from the same value.
        let texels: Vec<_> = v.rgba.chunks(4).collect();
        assert!(texels.iter().all(|c| c[0] == c[1] && c[1] == c[2]));
        assert!(
            texels.iter().any(|c| c[0] != texels[0][0]),
            "a pattern, not a flat colour"
        );
        let w = bake(&eval, &t, &region, 8, || true).unwrap();
        assert_ne!(v.id, w.id);
        assert!(bake(&eval, &t, &region, 8, || false).is_none());
    }
}
