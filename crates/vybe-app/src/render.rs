//! Render (Ctrl+R): ray traces the current view with `vybe-render` in the background and shows
//! it over the viewport, filling in tile by tile. Any change to the scene or the camera, or Esc,
//! puts the live viewport back.

use eframe::egui;
use vybe_core::camera::Camera;
use vybe_core::material::ObjectMaterial;
use vybe_core::scene::Scene;
use vybe_formats::texture::Texture;
use vybe_render::{Image, Progress, RenderScene, Settings, Tile};

use crate::app::App;
use crate::library::{MaterialLibrary, find_preset};
use crate::task::Task;

/// The texture a material refers to, from its preset's library.
pub fn find_texture(materials: &[MaterialLibrary], m: &ObjectMaterial, id: u32) -> Option<Texture> {
    if let Some(t) = m.texture(id) {
        return Some(t.clone());
    }
    let p = m.preset.as_ref()?;
    let (l, i) = find_preset(materials, p)?;
    materials[l].presets[i].texture(id).cloned()
}

/// The status line while the scene is being made ready.
const PREPARING: &str = "Preparing the scene…";

/// A copy of `scene` whose materials carry their presets' textures, so that it can be made
/// ready to ray trace away from the libraries. An object's own textures still come first.
fn with_textures(scene: &Scene, materials: &[MaterialLibrary]) -> Scene {
    let mut scene = scene.clone();
    for o in &mut scene.objects {
        let preset = o.material.preset.as_ref();
        if let Some((l, i)) = preset.and_then(|p| find_preset(materials, p)) {
            let textures = materials[l].presets[i].textures.clone();
            o.material.textures.extend(textures);
        }
    }
    scene
}

/// What a render looks like before any tile: nothing, so the live view shows through.
fn unrendered([w, h]: [u32; 2]) -> egui::ColorImage {
    egui::ColorImage::filled([w as usize, h as usize], egui::Color32::TRANSPARENT)
}

/// A render in progress or finished, and what it was made from.
pub struct RenderView {
    pub image: Image,
    pixels_done: u64,
    /// The tiles being worked on.
    pub active: Vec<Tile>,
    /// The image so far; see-through where no tile has arrived, so the live view shows.
    texture: egui::TextureHandle,
    task: Option<Task<Progress>>,
    scene: Scene,
    camera: Camera,
}

impl RenderView {
    /// Starts rendering what `build` makes, from `camera` at `size` pixels. `snapshot` is the
    /// document's scene it was taken from.
    pub fn start(
        ctx: &egui::Context,
        build: impl FnOnce() -> RenderScene + Send + 'static,
        snapshot: Scene,
        camera: Camera,
        [w, h]: [u32; 2],
        threads: usize,
    ) -> Self {
        let task = Task::spawn(ctx, move |sink| {
            vybe_render::with_threads(threads, move || {
                let scene = build();
                if !sink.alive() {
                    return;
                }
                let settings = Settings::default();
                vybe_render::render_tiles(&scene, &camera, (w, h), &settings, |news| {
                    sink.alive() && sink.send(news)
                });
            });
        });
        Self {
            image: Image::new(w, h),
            pixels_done: 0,
            active: Vec::new(),
            texture: ctx.load_texture("render", unrendered([w, h]), egui::TextureOptions::LINEAR),
            task: Some(task),
            scene: snapshot,
            camera,
        }
    }

    /// Takes in finished tiles. True while rendering.
    pub fn poll(&mut self) -> bool {
        let Some(task) = &mut self.task else {
            return false;
        };
        let (news, finished) = task.drain();
        for item in news {
            match item {
                Progress::Started(tile) => self.active.push(tile),
                Progress::Done(tile, rgb) => {
                    self.active.retain(|t| *t != tile);
                    self.pixels_done += u64::from(tile.width) * u64::from(tile.height);
                    self.image.put_tile(tile, &rgb);
                    let size = [tile.width as usize, tile.height as usize];
                    self.texture.set_partial(
                        [tile.x as usize, tile.y as usize],
                        egui::ColorImage::from_rgb(size, &rgb),
                        egui::TextureOptions::LINEAR,
                    );
                }
            }
        }
        if finished {
            self.task = None;
            self.active.clear();
        }
        self.task.is_some()
    }

    pub fn rendering(&self) -> bool {
        self.task.is_some()
    }

    /// Still making the scene ready: no tile has been begun.
    pub fn preparing(&self) -> bool {
        self.rendering() && self.pixels_done == 0 && self.active.is_empty()
    }

    /// 0..1.
    pub fn progress(&self) -> f32 {
        let all = u64::from(self.image.width) * u64::from(self.image.height);
        (self.pixels_done as f64 / all.max(1) as f64) as f32
    }

    /// Whether it still shows what's in the document.
    pub fn is_current(&self, scene: &Scene, camera: &Camera) -> bool {
        self.camera == *camera && self.scene.same_content(scene)
    }

    pub fn texture(&self) -> &egui::TextureHandle {
        &self.texture
    }
}

impl App {
    /// Makes the document's scene ready to ray trace, when called: that takes seconds for a
    /// big one, so call it in the background.
    pub(crate) fn render_scene(&self) -> impl FnOnce() -> RenderScene + Send + 'static {
        let scene = with_textures(&self.doc.scene, &self.library.materials);
        let tables = self.library.textures.tables();
        let moon = self.library.moon.clone();
        move || {
            let lookup = |m: &ObjectMaterial, id: u32| m.texture(id).cloned();
            RenderScene::new(&scene, &lookup, tables).with_moon(moon)
        }
    }

    /// Render: starts ray tracing the viewport's view at its size.
    pub(crate) fn start_render(&mut self, ctx: &egui::Context) {
        // Asking again for what's already under way changes nothing.
        let under_way = self
            .ui_state
            .render
            .as_ref()
            .is_some_and(|r| r.rendering() && r.is_current(&self.doc.scene, &self.doc.camera));
        if under_way {
            return;
        }
        let size = self.viewport_pixels(ctx);
        self.ui_state.render = Some(RenderView::start(
            ctx,
            self.render_scene(),
            self.doc.scene.clone(),
            self.doc.camera,
            size,
            self.settings.render_threads,
        ));
    }

    /// Keeps the render going, and drops it once the document moves on.
    pub(crate) fn render_frame(&mut self) {
        let Some(r) = &mut self.ui_state.render else {
            return;
        };
        if !r.is_current(&self.doc.scene, &self.doc.camera) {
            self.ui_state.render = None;
            return;
        }
        if r.poll() {
            self.ui_state.status = if r.preparing() {
                PREPARING.into()
            } else {
                format!("Rendering… {:.0}%", r.progress() * 100.0)
            };
        } else if self.ui_state.status.starts_with("Rendering") || self.ui_state.status == PREPARING
        {
            self.ui_state.status = "Rendered. Esc or any change returns to the live view.".into();
        }
    }

    /// Esc: back to the live viewport. True if a render was showing.
    pub(crate) fn close_render(&mut self) -> bool {
        let had = self.ui_state.render.take().is_some();
        let status = &self.ui_state.status;
        if had && (status.starts_with("Render") || status == PREPARING) {
            self.ui_state.status.clear();
        }
        had
    }
}

/// A finished render as the export writer takes it.
pub fn to_rgba(img: &Image) -> crate::renderer::Image {
    crate::renderer::Image {
        width: img.width,
        height: img.height,
        rgba: img
            .rgb
            .as_chunks::<3>()
            .0
            .iter()
            .flat_map(|&[r, g, b]| [r, g, b, 255])
            .collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use vybe_core::mesh::Primitive;
    use vybe_core::scene::Object;
    use vybe_formats::material::{Material, MaterialPreset};

    #[test]
    fn textures_are_found_through_the_preset() {
        let preset = MaterialPreset {
            pictures: Vec::new(),
            id: 1,
            name: "P".into(),
            material: Material::default(),
            preview: None,
            textures: vec![(7, Texture::default())],
        };
        let libs = vec![MaterialLibrary {
            file: Default::default(),
            name: "L".into(),
            presets: vec![preset.clone()],
        }];
        let m = ObjectMaterial::from_preset("L", &preset);
        assert!(find_texture(&libs, &m, 7).is_some());
        assert!(find_texture(&libs, &m, 8).is_none());
        assert!(find_texture(&libs, &ObjectMaterial::default(), 7).is_none());
    }

    #[test]
    fn a_materials_own_textures_come_first() {
        let own = Texture {
            name: "own".into(),
            ..Default::default()
        };
        let preset = MaterialPreset {
            pictures: Vec::new(),
            id: 1,
            name: "P".into(),
            material: Material::default(),
            preview: None,
            textures: vec![(7, Texture::default())],
        };
        let libs = vec![MaterialLibrary {
            file: Default::default(),
            name: "L".into(),
            presets: vec![preset.clone()],
        }];
        let mut m = ObjectMaterial::from_preset("L", &preset);
        m.textures = vec![(7, own.clone())];
        assert_eq!(find_texture(&libs, &m, 7), Some(own.clone()));
        // Without a preset at all (a scene file's material).
        m.preset = None;
        assert_eq!(find_texture(&libs, &m, 7), Some(own));
        assert!(find_texture(&libs, &m, 8).is_none());
    }

    #[test]
    fn rgba_for_export() {
        let img = Image {
            width: 2,
            height: 1,
            rgb: vec![1, 2, 3, 4, 5, 6],
        };
        assert_eq!(to_rgba(&img).rgba, vec![1, 2, 3, 255, 4, 5, 6, 255]);
    }

    #[test]
    fn the_live_view_shows_where_nothing_is_rendered_yet() {
        let blank = unrendered([3, 2]);
        assert_eq!(blank.resolution(), [3, 2]);
        assert!(blank.pixels().iter().all(|p| p.a() == 0));
    }

    #[test]
    fn a_scene_taken_for_rendering_finds_the_same_textures() {
        let own = Texture {
            name: "own".into(),
            ..Default::default()
        };
        let preset = MaterialPreset {
            pictures: Vec::new(),
            id: 1,
            name: "P".into(),
            material: Material::default(),
            preview: None,
            textures: vec![(7, Texture::default()), (8, Texture::default())],
        };
        let libs = vec![MaterialLibrary {
            file: Default::default(),
            name: "L".into(),
            presets: vec![preset.clone()],
        }];
        let mut scene = Scene::default();
        let mut object = Object::new("a", Primitive::Cube.mesh(), 10.0);
        object.material = ObjectMaterial::from_preset("L", &preset);
        object.material.textures = vec![(7, own)];
        scene.add(object);
        let taken = with_textures(&scene, &libs);
        for id in [7, 8, 9] {
            assert_eq!(
                taken.objects[0].material.texture(id).cloned(),
                find_texture(&libs, &scene.objects[0].material, id),
                "{id}"
            );
        }
    }

    #[test]
    fn the_window_is_told_while_the_scene_is_being_prepared() {
        let ctx = egui::Context::default();
        let (ready, wait) = std::sync::mpsc::channel::<()>();
        let scene = Scene::default();
        let build = move || {
            wait.recv().unwrap();
            let tables = Arc::new(vybe_materials::Tables::fallback());
            RenderScene::new(&Scene::default(), &|_, _| None, tables)
        };
        // Starting returns at once, though the scene isn't ready.
        let mut r = RenderView::start(&ctx, build, scene, Camera::default(), [20, 40], 0);
        assert!(r.poll() && r.preparing());
        ready.send(()).unwrap();
        while r.poll() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert!(!r.preparing());
        assert_eq!(r.progress(), 1.0);
    }

    #[test]
    fn a_render_follows_the_document() {
        let ctx = egui::Context::default();
        let mut scene = Scene::default();
        scene.add(Object::new("a", Primitive::Cube.mesh(), 10.0));
        let rs = RenderScene::new(
            &scene,
            &|_, _| None,
            Arc::new(vybe_materials::Tables::fallback()),
        );
        let cam = Camera::default();
        let mut r = RenderView::start(&ctx, move || rs, scene.clone(), cam, [20, 40], 0);
        while r.poll() {
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        assert_eq!(r.progress(), 1.0);
        assert!(r.image.rgb.iter().any(|&v| v != 0), "something was drawn");
        assert!(r.active.is_empty());
        assert_eq!(r.texture().resolution(), [20, 40]);
        assert!(r.is_current(&scene, &cam));
        let mut moved = cam;
        moved.yaw += 0.1;
        assert!(!r.is_current(&scene, &moved));
        scene.objects[0].position.x += 1.0;
        assert!(!r.is_current(&scene, &cam));
    }
}
