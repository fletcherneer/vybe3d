//! vybe3d: a modern rebuild of Bryce 3D. Currently a scene builder: Bryce's primitives, the CD's
//! models and terrain maps (or your own OBJ/DXF/TIFF files), placed under any of Bryce's skies in
//! a live GPU viewport.

mod cli;
mod disc;
mod document;
mod export;
mod import;
mod library;
mod mesh;
mod project;
mod renderer;
mod scene;
mod thumbs;
mod ui;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui;
use glam::camera::rh::{proj::directx as proj, view::look_at_mat4};
use glam::{Mat4, Vec3};
use import::{Asset, AssetKind};
use library::SkyLibrary;
use mesh::{Mesh, Primitive};
use scene::{History, Object, Scene, Source};
use vybe_formats::Rgb;
use vybe_formats::sky::{Sky, SkyMode, SunLight};

fn main() -> eframe::Result {
    if let Some(code) = cli::run() {
        std::process::exit(code);
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("vybe3d")
            .with_inner_size([1500.0, 900.0])
            .with_min_inner_size([900.0, 560.0])
            .with_drag_and_drop(true),
        renderer: eframe::Renderer::Wgpu,
        ..Default::default()
    };
    eframe::run_native("vybe3d", options, Box::new(|cc| Ok(Box::new(App::new(cc)))))
}

/// What to draw besides the scene itself.
#[derive(Clone, Copy)]
struct View {
    grid: bool,
    shadows: bool,
    /// Highlight the selected layer.
    selection: bool,
}

struct Camera {
    yaw: f32,
    pitch: f32,
    distance: f32,
    target: Vec3,
    fov_deg: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            yaw: 0.6,
            pitch: 0.18,
            distance: 120.0,
            target: Vec3::new(0.0, 8.0, 0.0),
            fov_deg: 55.0,
        }
    }
}

impl Camera {
    fn position(&self) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let p = self.target + Vec3::new(sy * cp, sp, cy * cp) * self.distance;
        Vec3::new(p.x, p.y.max(0.3), p.z)
    }

    /// Orthonormal (forward, right, up) basis.
    fn basis(&self) -> (Vec3, Vec3, Vec3) {
        let fwd = (self.target - self.position()).normalize_or(Vec3::NEG_Z);
        let right = fwd.cross(Vec3::Y).normalize_or(Vec3::X);
        (fwd, right, right.cross(fwd))
    }

    /// World-space ray through a point of the viewport rect.
    fn ray(&self, rect: egui::Rect, p: egui::Pos2) -> (Vec3, Vec3) {
        let x = (p.x - rect.left()) / rect.width() * 2.0 - 1.0;
        let y = 1.0 - (p.y - rect.top()) / rect.height() * 2.0;
        let tan = (self.fov_deg.to_radians() * 0.5).tan();
        let aspect = rect.width() / rect.height().max(1.0);
        let (f, r, u) = self.basis();
        (
            self.position(),
            (f + r * x * tan * aspect + u * y * tan).normalize(),
        )
    }
}

/// The sky being shown: a working copy of a decoded preset.
struct CurrentSky {
    /// The preset it started from (library, index), if it's one we have.
    origin: Option<(usize, usize)>,
    name: String,
    sky: Sky,
    sun: SunLight,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Shapes,
    Models,
    Terrains,
    Skies,
}

/// An in-progress viewport drag of an object.
struct Grab {
    object: usize,
    /// Offset from the grab point to the object's origin.
    offset: Vec3,
    plane_y: f32,
    vertical: bool,
    start_y: f32,
    start_pointer_y: f32,
}

struct App {
    data_dir: Option<PathBuf>,
    libraries: Vec<SkyLibrary>,
    assets: Vec<Asset>,
    current: Option<CurrentSky>,
    scene: Scene,
    history: History,
    camera: Camera,
    tab: Tab,
    search: String,
    /// The sky layer is selected (its settings show in Properties).
    sky_selected: bool,
    /// Bryce's thumbnail of each sky preset, per library.
    sky_thumbs: Vec<Vec<Option<egui::TextureHandle>>>,
    /// Pictures of the basic shapes for the Library, made on first use.
    shape_thumbs: Vec<egui::TextureHandle>,
    /// Pictures of the library's models and terrains, rendered in the background on first use.
    model_thumbs: thumbs::AssetThumbs,
    terrain_thumbs: thumbs::AssetThumbs,
    /// Layers panel: the layer being dragged to a new position.
    layer_drag: Option<usize>,
    /// Layers panel: the layer whose name is being edited.
    renaming: Option<usize>,
    /// The open `.vybe` document: its path, saved state, recent files and dialogs.
    doc: document::Document,
    /// Where the viewport was last drawn (thumbnails are cropped from it).
    viewport_rect: egui::Rect,
    /// File → Export Image… settings and progress.
    export: export::Export,
    /// File → Import Bryce 3D CD… window.
    disc: disc::DiscImport,
    /// `--export`: render to an image and quit.
    auto_export: Option<export::AutoExport>,
    mesh_cache: HashMap<PathBuf, Arc<Mesh>>,
    primitive_cache: HashMap<&'static str, Arc<Mesh>>,
    grab: Option<Grab>,
    status: String,
    show_grid: bool,
    shadows: bool,
    animate_clouds: bool,
    uniform_scale: bool,
    time: f32,
    gpu_ok: bool,
}

fn default_sun() -> SunLight {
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

impl App {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        let gpu_ok = cc.wgpu_render_state.as_ref().map(renderer::init).is_some();
        ui::style(&cc.egui_ctx);
        let mut app = Self {
            data_dir: None,
            libraries: Vec::new(),
            assets: Vec::new(),
            current: None,
            scene: Scene::default(),
            history: History::default(),
            camera: Camera::default(),
            tab: Tab::Shapes,
            search: String::new(),
            sky_selected: false,
            sky_thumbs: Vec::new(),
            shape_thumbs: Vec::new(),
            model_thumbs: thumbs::AssetThumbs::default(),
            terrain_thumbs: thumbs::AssetThumbs::default(),
            layer_drag: None,
            renaming: None,
            doc: document::Document::with_recent(cc.storage.and_then(|s| s.get_string(RECENT_KEY))),
            viewport_rect: egui::Rect::NOTHING,
            export: export::Export::default(),
            disc: disc::DiscImport::default(),
            auto_export: None,
            mesh_cache: HashMap::new(),
            primitive_cache: HashMap::new(),
            grab: None,
            status: String::new(),
            show_grid: true,
            shadows: true,
            animate_clouds: false,
            uniform_scale: true,
            time: 0.0,
            gpu_ok,
        };
        app.load_library(&cc.egui_ctx, library::find_data_dir());
        if !app.libraries.is_empty() {
            app.select_sky(0, 0);
        }
        // A fresh document starts out "saved"; anything added from here on is a change.
        app.history.reset(&app.scene);
        app.mark_saved();
        for f in library::startup_files() {
            if is_project(&f) {
                app.open(&f);
            } else {
                app.add_file(&f);
            }
        }
        // Frame imported files; an opened project keeps its saved camera.
        if !app.scene.objects.is_empty() && app.doc.path.is_none() {
            app.scene.selected = None;
            app.frame_selected();
        }
        // `--sky "<preset name>"` starts with that preset, its settings open.
        if let Some(want) = library::option("--sky").map(|s| s.trim().to_lowercase()) {
            let found = app.libraries.iter().enumerate().find_map(|(li, l)| {
                l.presets
                    .iter()
                    .position(|p| p.name.trim().to_lowercase() == want)
                    .map(|pi| (li, pi))
            });
            match found {
                Some((l, i)) => {
                    app.select_sky(l, i);
                    app.sky_selected = true;
                }
                None => app.status = format!("No sky preset named \"{want}\""),
            }
        }
        app.auto_export = export::AutoExport::from_args();
        if std::env::args().any(|a| a == "--face-sun") {
            app.face_sun();
        }
        app
    }

    /// Loads the Bryce library in `dir` (skies, model and terrain lists), or clears it.
    fn load_library(&mut self, ctx: &egui::Context, dir: Option<PathBuf>) {
        let (libraries, errors) = dir.as_deref().map(library::load_skies).unwrap_or_default();
        let assets = dir
            .as_deref()
            .map(|d| import::scan(&d.join("cd")))
            .unwrap_or_default();
        let status = match (&dir, libraries.is_empty()) {
            (_, false) => format!(
                "Loaded {} skies, {} models and {} terrain maps",
                libraries.iter().map(|l| l.presets.len()).sum::<usize>(),
                assets.iter().filter(|a| a.kind == AssetKind::Model).count(),
                assets
                    .iter()
                    .filter(|a| a.kind == AssetKind::Terrain)
                    .count()
            ),
            _ => "No Bryce library yet: use File → Import Bryce 3D CD… for its skies, models \
                  and terrains"
                .into(),
        };
        self.status = errors
            .first()
            .map(|e| format!("{status} (problem: {e})"))
            .unwrap_or(status);
        // Keep the current sky linked to its preset, which may now sit at another index.
        let preset = self.current.as_ref().and_then(|c| c.origin).map(|(l, i)| {
            (
                self.libraries[l].name.clone(),
                self.libraries[l].presets[i].name.clone(),
            )
        });
        self.sky_thumbs = ui::sky_thumbnails(ctx, &libraries);
        self.libraries = libraries;
        self.assets = assets;
        self.data_dir = dir;
        self.mesh_cache.clear();
        self.model_thumbs = thumbs::AssetThumbs::default();
        self.terrain_thumbs = thumbs::AssetThumbs::default();
        if let Some(cur) = &mut self.current {
            let found = preset.and_then(|(l, n)| find_preset(&self.libraries, &l, &n));
            cur.origin = found;
        }
    }

    /// Switches to a freshly imported library. An untouched new document also gets its first sky.
    pub(crate) fn use_library(&mut self, ctx: &egui::Context, dir: PathBuf) {
        self.load_library(ctx, Some(dir));
        if self.current.is_none() && !self.libraries.is_empty() {
            let untouched = !self.is_dirty();
            self.select_sky(0, 0);
            if untouched {
                self.mark_saved();
            }
        }
    }

    fn select_sky(&mut self, library: usize, index: usize) {
        let p = &self.libraries[library].presets[index];
        self.current = Some(CurrentSky {
            origin: Some((library, index)),
            name: p.name.clone(),
            sky: p.sky.clone(),
            sun: p.sun.clone().unwrap_or_else(default_sun),
        });
    }

    /// Where new objects go: under the view's centre, on the ground.
    fn drop_point(&self) -> Vec3 {
        Vec3::new(self.camera.target.x, 0.0, self.camera.target.z)
    }

    fn add_object(&mut self, mut o: Object) {
        let p = self.drop_point();
        o.position.x = p.x;
        o.position.z = p.z;
        // Step sideways until it doesn't overlap anything already there.
        for _ in 0..64 {
            let (lo, hi) = o.bounds();
            let overlaps = self.scene.objects.iter().filter(|x| x.visible).any(|x| {
                let (a, b) = x.bounds();
                lo.x < b.x && hi.x > a.x && lo.z < b.z && hi.z > a.z
            });
            if !overlaps {
                break;
            }
            o.position.x += (hi.x - lo.x) * 0.55 + 2.0;
        }
        self.status = format!("Added {} ({} triangles)", o.name, o.mesh.triangle_count());
        self.scene.add(o);
        self.sky_selected = false;
    }

    fn add_primitive(&mut self, p: Primitive) {
        let mesh = self
            .primitive_cache
            .entry(p.name())
            .or_insert_with(|| p.mesh())
            .clone();
        let mut o = Object::new(p.name(), mesh, 10.0);
        o.source = Source::Primitive(p);
        if matches!(p, Primitive::Disc | Primitive::Square) {
            o.position.y = 0.05; // Flat shapes sit just above the ground instead of z-fighting it.
        }
        self.add_object(o);
    }

    fn add_file(&mut self, path: &Path) {
        let mesh = match self.mesh_cache.get(path) {
            Some(m) => Ok(m.clone()),
            None => import::load(path).inspect(|m| {
                self.mesh_cache.insert(path.to_path_buf(), m.clone());
            }),
        };
        match mesh {
            Ok(mesh) => {
                let name = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().trim().to_owned())
                    .unwrap_or_else(|| "Object".into());
                let mut o = if import::kind_of(path) == Some(AssetKind::Terrain) {
                    let mut o = Object::new(name, mesh, 1.0);
                    o.scale = import::TERRAIN_SCALE;
                    o.drop_to_ground();
                    o
                } else {
                    Object::new(name, mesh, 10.0)
                };
                o.source = self.source_for(path);
                self.add_object(o);
            }
            Err(e) => self.status = format!("Couldn't import {}: {e:#}", path.display()),
        }
    }

    fn frame_selected(&mut self) {
        let bounds = match self.scene.selected.and_then(|i| self.scene.objects.get(i)) {
            Some(o) => Some(o.bounds()),
            None => self
                .scene
                .objects
                .iter()
                .filter(|o| o.visible)
                .map(Object::bounds)
                .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1))),
        };
        if let Some((lo, hi)) = bounds {
            self.camera.target = (lo + hi) * 0.5;
            let r = ((hi - lo).length() * 0.5).max(1.0);
            self.camera.distance =
                (r / (self.camera.fov_deg.to_radians() * 0.5).sin() * 1.1).clamp(5.0, 3000.0);
        }
    }

    fn sun_dir(&self) -> Vec3 {
        let d = self
            .current
            .as_ref()
            .map(|c| c.sun.direction)
            .unwrap_or([-0.5, 0.5, -0.7]);
        Vec3::new(d[0] as f32, d[1] as f32, d[2] as f32).normalize_or(Vec3::Y)
    }

    /// An orthographic sun camera covering every object and the shadows they cast on the ground.
    fn light_matrix(&self) -> Mat4 {
        let d = self.sun_dir();
        let Some((mut lo, mut hi)) = self
            .scene
            .objects
            .iter()
            .filter(|o| o.visible)
            .map(Object::bounds)
            .reduce(|a, b| (a.0.min(b.0), a.1.max(b.1)))
        else {
            return Mat4::IDENTITY;
        };
        let reach = hi.y.max(0.0) / d.y.max(0.25);
        let spread = Vec3::new(reach, 0.0, reach);
        lo = lo.min(Vec3::new(lo.x, 0.0, lo.z)) - spread;
        hi += spread;
        let centre = (lo + hi) * 0.5;
        let r = ((hi - lo).length() * 0.5).max(1.0);
        let up = if d.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
        let view = look_at_mat4(centre + d * r * 2.0, centre, up);
        proj::orthographic(-r, r, -r, r, 0.0, r * 4.0) * view
    }

    /// The viewport's frame: `rect` in points, rendered at `ppp` pixels per point.
    fn frame(&self, rect: egui::Rect, ppp: f32) -> renderer::Frame {
        let size = [
            (rect.width() * ppp).round().max(0.0) as u32,
            (rect.height() * ppp).round().max(0.0) as u32,
        ];
        self.frame_sized(
            size,
            View {
                grid: self.show_grid,
                shadows: self.shadows,
                // Thumbnails show the scene, not the selection.
                selection: !self.doc.capturing(),
            },
        )
    }

    /// The scene from the current camera, rendered at `size` pixels. A different shape from the
    /// viewport keeps the vertical field of view and shows more or less at the sides.
    fn frame_sized(&self, size: [u32; 2], view: View) -> renderer::Frame {
        let c = &self.camera;
        let aspect = size[0] as f32 / size[1].max(1) as f32;
        let pos = c.position();
        let (fwd, right, up) = c.basis();
        let tan = (c.fov_deg.to_radians() * 0.5).tan();
        let view_proj = proj::perspective_infinite_reverse(c.fov_deg.to_radians(), aspect, 0.1)
            * look_at_mat4(pos, c.target, Vec3::Y);
        let v4 = |v: Vec3, w: f32| [v.x, v.y, v.z, w];
        let sd = self.sun_dir();
        let mut g = renderer::Globals {
            view_proj: view_proj.to_cols_array_2d(),
            light_vp: self.light_matrix().to_cols_array_2d(),
            cam_pos: v4(pos, 0.0),
            cam_fwd: v4(fwd, tan),
            cam_right: v4(right, aspect),
            cam_up: v4(up, self.time),
            sun_dir: v4(sd, 1.0),
            sun_color: [1.0; 4],
            halo_color: [1.0, 0.9, 0.7, 0.0],
            horizon: [0.75, 0.8, 0.9, 0.0],
            dome: [0.25, 0.45, 0.8, 0.0],
            ambient: [0.5, 0.5, 0.55, 1.0],
            haze: [0.8, 0.85, 0.9, 0.3],
            fog: [1.0, 1.0, 1.0, 0.0],
            clouds: [0.0, 0.3, 1.0, 20.0],
            cumulus: [1.0, 1.0, 1.0, 0.8],
            extra: [
                0.0,
                if view.grid { 1.0 } else { 0.0 },
                if view.shadows { 1.0 } else { 0.0 },
                0.0,
            ],
            light: [1.0; 4],
            stratus: [1.0, 1.0, 1.0, 1.0],
            wash: [0.0; 4],
        };
        if let Some(cur) = &self.current {
            let (s, sun) = (&cur.sky, &cur.sun);
            let rgb = |c: Rgb, w: f64| [c.0[0], c.0[1], c.0[2], w as f32];
            let (zenith, horizon) = sky_palette(s, sd.y);
            let off = s.mode() == SkyMode::AtmosphereOff;
            g.sun_dir[3] = sun.intensity as f32;
            g.sun_color = rgb(sun.disc_color, 0.0);
            g.halo_color = rgb(sun.halo_color, 0.0);
            g.light = rgb(sun.light_color, 0.0);
            g.horizon = rgb(horizon, 0.0);
            g.dome = rgb(zenith, 0.0);
            let (cumulus, stratus) = s.cloud_layers();
            let layers = u8::from(cumulus) | (u8::from(stratus) << 1);
            g.stratus = rgb(s.cirrus_color, f64::from(layers));
            g.wash = rgb(s.dome_color, if off { 1.0 } else { 0.0 });
            g.ambient = rgb(s.ambient_color, s.ambient_intensity);
            g.haze = rgb(s.haze_color, s.haze_amount);
            g.fog = rgb(s.fog_color, s.fog_amount);
            g.clouds = [
                s.cloud_cover as f32,
                s.cloud_frequency as f32,
                s.cloud_amplitude as f32,
                s.cloud_height as f32,
            ];
            g.cumulus = rgb(s.cumulus_color, s.shadow_intensity);
            g.extra[0] = s.fog_height as f32;
        }
        let draws = self
            .scene
            .objects
            .iter()
            .enumerate()
            .filter(|(_, o)| o.visible)
            .map(|(i, o)| renderer::Draw {
                mesh: o.mesh.clone(),
                model: o.matrix(),
                color: o.color,
                selected: view.selection && self.scene.selected == Some(i),
            })
            .collect();
        renderer::Frame {
            globals: g,
            draws,
            size,
        }
    }

    // ------------------------------------------------------------------ viewport

    fn viewport(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        self.viewport_rect = rect;
        let resp = ui.allocate_rect(rect, egui::Sense::click_and_drag());
        let pointer = resp.interact_pointer_pos().or(resp.hover_pos());

        if resp.drag_started_by(egui::PointerButton::Primary)
            && let Some(p) = ui.input(|i| i.pointer.press_origin())
        {
            let (o, d) = self.camera.ray(rect, p);
            if let Some((idx, t)) = self.scene.pick(o, d) {
                let hit = o + d * t;
                self.select_object(Some(idx));
                let obj = &self.scene.objects[idx];
                self.grab = Some(Grab {
                    object: idx,
                    offset: obj.position - hit,
                    plane_y: hit.y,
                    vertical: ui.input(|i| i.modifiers.shift),
                    start_y: obj.position.y,
                    start_pointer_y: p.y,
                });
            }
        }
        if resp.dragged_by(egui::PointerButton::Primary) {
            match (&self.grab, pointer) {
                (Some(g), Some(p)) if g.object < self.scene.objects.len() => {
                    if g.vertical {
                        let k = self.camera.distance * 0.003;
                        self.scene.objects[g.object].position.y =
                            g.start_y + (g.start_pointer_y - p.y) * k;
                    } else {
                        let (o, d) = self.camera.ray(rect, p);
                        if d.y.abs() > 1e-4 {
                            let t = (g.plane_y - o.y) / d.y;
                            if t > 0.0 && t < 20_000.0 {
                                let hit = o + d * t;
                                let obj = &mut self.scene.objects[g.object];
                                obj.position.x = hit.x + g.offset.x;
                                obj.position.z = hit.z + g.offset.z;
                            }
                        }
                    }
                }
                _ => {
                    let d = resp.drag_delta();
                    self.camera.yaw -= d.x * 0.006;
                    self.camera.pitch = (self.camera.pitch + d.y * 0.005).clamp(-0.3, 1.5);
                }
            }
        }
        if resp.drag_stopped() {
            self.grab = None;
        }
        if resp.dragged_by(egui::PointerButton::Secondary)
            || resp.dragged_by(egui::PointerButton::Middle)
        {
            let d = resp.drag_delta();
            let (_, right, up) = self.camera.basis();
            let k = self.camera.distance * 0.0015;
            self.camera.target += (-right * d.x + up * d.y) * k;
            self.camera.target.y = self.camera.target.y.max(0.0);
        }
        if resp.clicked()
            && let Some(p) = pointer
        {
            let (o, d) = self.camera.ray(rect, p);
            let hit = self.scene.pick(o, d).map(|h| h.0);
            self.select_object(hit);
            if hit.is_none() {
                self.sky_selected = false;
            }
        }
        if resp.double_clicked() && self.scene.selected.is_some() {
            self.frame_selected();
        }
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            let zoom = ui.input(|i| i.zoom_delta());
            self.camera.distance =
                (self.camera.distance * (1.0 - scroll * 0.0015) / zoom).clamp(2.0, 5000.0);
        }

        if self.gpu_ok {
            let ppp = ui.ctx().pixels_per_point();
            renderer::paint(ui, rect, self.frame(rect, ppp));
        } else {
            ui.painter()
                .rect_filled(rect, 0.0, egui::Color32::from_gray(30));
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "GPU renderer unavailable",
                egui::FontId::proportional(16.0),
                egui::Color32::GRAY,
            );
        }
        let hint = if self.doc.capturing() {
            ""
        } else {
            "Drag: orbit · Drag object: move (Shift: up/down) · Right-drag: pan · Scroll: zoom · F: frame · Del · Ctrl+D · Ctrl+Z"
        };
        ui.painter().text(
            rect.left_bottom() + egui::vec2(10.0, -10.0),
            egui::Align2::LEFT_BOTTOM,
            hint,
            egui::FontId::proportional(12.0),
            egui::Color32::from_white_alpha(170),
        );
        if ui.input(|i| !i.raw.hovered_files.is_empty()) {
            ui.painter()
                .rect_filled(rect, 0.0, egui::Color32::from_black_alpha(120));
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Drop to import",
                egui::FontId::proportional(24.0),
                egui::Color32::WHITE,
            );
        }
    }

    /// Turns the camera, level, towards the sun (Bryce's sky previews are framed this way).
    fn face_sun(&mut self) {
        let d = self.sun_dir();
        if d.x.abs() + d.z.abs() > 1e-4 {
            // `Camera::position` puts the eye at +(sin yaw, ·, cos yaw) from the target.
            self.camera.yaw = (-d.x).atan2(-d.z);
        }
        self.camera.pitch = 0.0;
    }

    fn select_object(&mut self, i: Option<usize>) {
        self.scene.selected = i;
        if i.is_some() {
            self.sky_selected = false;
        }
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        {
            // Document shortcuts work even while typing in a field, as in other editors.
            use document::{Command, Intent};
            use egui::{Key, KeyboardShortcut as S, Modifiers as M};
            let pressed = |m, k| ctx.input_mut(|i| i.consume_shortcut(&S::new(m, k)));
            // Shift variants first: egui matches Ctrl+S on Ctrl+Shift+S too.
            if pressed(M::COMMAND | M::SHIFT, Key::S) {
                self.command(Command::SaveAs);
            } else if pressed(M::COMMAND, Key::S) {
                self.command(Command::Save);
            } else if pressed(M::COMMAND, Key::O) {
                self.command(Command::Intent(Intent::Open(None)));
            } else if pressed(M::COMMAND, Key::N) {
                self.command(Command::Intent(Intent::New));
            } else if pressed(M::COMMAND, Key::I) {
                self.command(Command::Import);
            } else if pressed(M::COMMAND, Key::E) {
                self.open_export();
            } else if pressed(M::COMMAND, Key::Q) {
                self.command(Command::Intent(Intent::Quit));
            }
        }
        if self.doc.confirm.is_some()
            || self.doc.error.is_some()
            || self.export.open
            || self.disc.open
        {
            return; // A dialog is up: leave the scene alone.
        }
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        use egui::{Key, KeyboardShortcut as S, Modifiers as M};
        let pressed = |m, k| ctx.input_mut(|i| i.consume_shortcut(&S::new(m, k)));
        if pressed(M::COMMAND | M::SHIFT, Key::Z) || pressed(M::COMMAND, Key::Y) {
            self.history.redo(&mut self.scene);
        }
        if pressed(M::COMMAND, Key::Z) {
            self.history.undo(&mut self.scene);
        }
        if pressed(M::COMMAND, Key::D) {
            self.scene.duplicate_selected();
        }
        if pressed(M::NONE, Key::Delete) || pressed(M::NONE, Key::Backspace) {
            self.scene.delete_selected();
        }
        if pressed(M::NONE, Key::F) {
            self.frame_selected();
        }
        if pressed(M::NONE, Key::Escape) {
            self.scene.selected = None;
            self.sky_selected = false;
        }
    }
}

impl eframe::App for App {
    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string(RECENT_KEY, self.doc.recent_text());
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.animate_clouds {
            self.time += ctx.input(|i| i.stable_dt).min(0.1);
            ctx.request_repaint();
        }
        for f in ctx.input(|i| i.raw.dropped_files.clone()) {
            let p = f.path().to_path_buf();
            if is_project(&p) {
                self.command(document::Command::Intent(document::Intent::Open(Some(p))));
            } else {
                self.add_file(&p);
            }
        }
        self.shortcuts(&ctx);
        for (path, mesh) in self.model_thumbs.poll(&ctx) {
            self.mesh_cache.entry(path).or_insert(mesh);
        }
        // Terrain meshes are big (~2 MB each): load them again when one is added.
        self.terrain_thumbs.poll(&ctx);

        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.weak(&self.status);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.weak(format!(
                        "{} layers · {} triangles",
                        self.scene.objects.len() + 1,
                        self.scene
                            .objects
                            .iter()
                            .filter(|o| o.visible)
                            .map(|o| o.mesh.triangle_count())
                            .sum::<usize>()
                    ));
                });
            });
        });
        egui::Panel::left("library")
            .resizable(true)
            .default_size(260.0)
            .frame(ui::panel_frame())
            .show(ui, |ui| self.library_panel(ui));
        egui::Panel::right("inspector")
            .resizable(true)
            .default_size(330.0)
            .frame(ui::panel_frame())
            .show(ui, |ui| {
                // Photoshop-style stack: Properties on top, Layers below.
                egui::Panel::bottom("layers")
                    .resizable(true)
                    .default_size(300.0)
                    .min_size(140.0)
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| self.layers_panel(ui));
                self.properties_panel(ui);
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.viewport(ui));

        if self.scene.selected.is_some() {
            self.sky_selected = false;
        }
        if !ctx.input(|i| i.pointer.any_down()) {
            self.history.settle(&self.scene);
        }
        // Last, so their dialogs draw over everything.
        self.export_frame(&ctx, frame);
        self.auto_export_frame(&ctx, frame);
        self.disc_import_frame(&ctx);
        self.document_frame(&ctx, frame);
    }
}

const RECENT_KEY: &str = "recent_files";

/// Where the preset `name` of library `library` is, by name.
fn find_preset(libraries: &[SkyLibrary], library: &str, name: &str) -> Option<(usize, usize)> {
    let l = libraries.iter().position(|l| l.name == library)?;
    let i = libraries[l].presets.iter().position(|p| p.name == name)?;
    Some((l, i))
}

fn is_project(p: &Path) -> bool {
    p.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(project::EXTENSION))
}

/// Zenith and horizon colours for the sky's mode (docs/formats/sky.md). `e` is the sun's
/// elevation (direction y). The Soft/Darker fit comes from Bryce's own thumbnails of cloudless,
/// low-haze presets: the sun-driven colour is the zenith, lifted slightly towards white when the
/// sun is high. Darker mode differs mainly near the horizon.
fn sky_palette(s: &Sky, e: f32) -> (Rgb, Rgb) {
    let mix =
        |a: Rgb, b: [f32; 3], t: f32| Rgb(std::array::from_fn(|i| a.0[i] + (b[i] - a.0[i]) * t));
    let scale = |c: Rgb, k: f32| Rgb(c.0.map(|v| v * k));
    match s.mode() {
        // The guide calls Custom's horizon colour "the least obviously used": a thin band only.
        SkyMode::Custom => (s.base_color, mix(s.base_color, s.horizon_color.0, 0.3)),
        SkyMode::AtmosphereOff => (s.default_color, s.default_color),
        mode @ (SkyMode::Soft | SkyMode::Darker) => {
            let lift = 0.25 * e.max(0.0).powi(2);
            let zenith = scale(mix(Sky::sun_sky_color(f64::from(e)), [1.0; 3], lift), 0.85);
            let glow = Sky::sun_horizon_color(f64::from(e)).0;
            let horizon = mix(mix(zenith, glow, 0.2), [1.0; 3], 0.15);
            let k = if mode == SkyMode::Darker { 0.85 } else { 1.0 };
            (zenith, scale(horizon, k))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vybe_formats::sky::SkyPreset;

    fn lib(name: &str, presets: &[&str]) -> SkyLibrary {
        SkyLibrary {
            name: name.into(),
            presets: presets
                .iter()
                .map(|p| SkyPreset {
                    id: 0,
                    name: (*p).into(),
                    sky: Sky::default(),
                    sun: None,
                    preview: None,
                })
                .collect(),
        }
    }

    /// Presets are found by library and name, so a reloaded library (or an opened project)
    /// relinks the sky even when indices moved.
    #[test]
    fn presets_are_found_by_name() {
        let libs = [
            lib("Sky 1", &["Dawn", "Dusk"]),
            lib("Sky 2", &["Dusk", "Night"]),
        ];
        assert_eq!(find_preset(&libs, "Sky 2", "Dusk"), Some((1, 0)));
        assert_eq!(find_preset(&libs, "Sky 1", "Dusk"), Some((0, 1)));
        assert_eq!(find_preset(&libs, "Sky 1", "Night"), None);
        assert_eq!(find_preset(&libs, "Sky 9", "Dawn"), None);
        assert_eq!(find_preset(&[], "Sky 1", "Dawn"), None);
    }
}
