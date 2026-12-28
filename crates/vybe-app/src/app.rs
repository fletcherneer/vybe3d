//! The editor's state and the actions on it. State is grouped by what it's about: the open
//! document ([`Doc`]: scene, undo history, camera), the file it lives in
//! ([`document::FileState`]), the asset library ([`Library`]) and transient UI state
//! ([`UiState`]). Panels live in `ui/`, the viewport in `viewport.rs`, the File workflow in
//! `document.rs`.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use eframe::egui;
use glam::Vec3;
use vybe_core::assets::AssetCache;
use vybe_core::br3;
use vybe_core::camera::Camera;
use vybe_core::import::{self, Asset, AssetKind};
use vybe_core::material::ObjectMaterial;
use vybe_core::mesh::{Mesh, Primitive};
use vybe_core::plane::PlaneKind;
use vybe_core::project;
use vybe_core::scene::{self, History, Object, ObjectId, Scene, SceneSky, Source};
use vybe_core::terrain::Terrain;

use crate::appearance;
use crate::library::{self, MaterialLibrary, ModelLibrary, SkyLibrary};
use crate::recovery;
use crate::settings::Settings;
use crate::settings::ThemeChoice;
use crate::{disc, document, export, progress, textures, thumbs, ui, viewport};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Shapes,
    Models,
    Terrains,
    Materials,
    Skies,
}

/// The open document: what's saved in a project, and the undo history over it.
#[derive(Default)]
pub struct Doc {
    pub scene: Scene,
    pub history: History,
    /// Saved with the project, but moving the view isn't an undoable edit.
    pub camera: Camera,
}

/// The user's asset library and everything derived from it.
#[derive(Default)]
pub struct Library {
    /// Sky preset libraries (`.bsk` files), each a list of presets.
    pub skies: Vec<SkyLibrary>,
    /// Material preset libraries (`.mat` files).
    pub materials: Vec<MaterialLibrary>,
    /// The CD's object libraries (`.obp`), each a list of models.
    pub models: Vec<ModelLibrary>,
    /// Bryce's picture of each of those models.
    pub library_model_thumbs: ui::PresetThumbs,
    /// The CD's scenes, offered under File › Open Example.
    pub examples: Vec<import::ExampleGroup>,
    /// Models and terrain maps found on the imported CD.
    pub assets: Vec<Asset>,
    /// Loaded meshes, and the library folder.
    pub cache: AssetCache,
    /// Bryce's thumbnail of each sky preset, per library.
    pub sky_thumbs: ui::PresetThumbs,
    /// Bryce's thumbnail of each material preset, per library.
    pub material_thumbs: ui::PresetThumbs,
    /// Pictures of the basic shapes, made on first use.
    pub shape_thumbs: Vec<egui::TextureHandle>,
    /// Pictures of the infinite planes, made on first use.
    pub plane_thumbs: Vec<egui::TextureHandle>,
    /// Pictures of the models and terrains, rendered in the background on first use.
    pub model_thumbs: thumbs::AssetThumbs,
    pub terrain_thumbs: thumbs::AssetThumbs,
    /// Material textures baked for the viewport.
    pub textures: textures::TextureBakes,
    /// Bryce's picture of the moon, for renders.
    pub moon: Option<std::sync::Arc<vybe_formats::preview::Preview>>,
}

impl Library {
    /// The (library, preset) indices of a sky preset, found by name so it survives reloads.
    pub fn find_preset(&self, preset: &vybe_core::project::PresetRef) -> Option<(usize, usize)> {
        library::find_preset(&self.skies, preset)
    }

    /// The same for a material preset.
    pub fn find_material(&self, preset: &vybe_core::project::PresetRef) -> Option<(usize, usize)> {
        library::find_preset(&self.materials, preset)
    }

    /// What to call a sky preset: its name, or its library and number when it has no real one.
    pub fn sky_label(&self, preset: &vybe_core::project::PresetRef) -> String {
        label(self.find_preset(preset), preset)
    }

    /// The same for a material preset.
    pub fn material_label(&self, preset: &vybe_core::project::PresetRef) -> String {
        label(self.find_material(preset), preset)
    }

    pub fn has_data(&self) -> bool {
        self.cache.data_dir().is_some()
    }
}

/// Panel and interaction state that isn't part of the document.
pub struct UiState {
    pub tab: Tab,
    pub search: String,
    /// The sky layer is selected (its settings show in Properties).
    pub sky_selected: bool,
    /// Properties: the selected model's group id and how far it has been turned.
    pub group_turn: (u64, f32),
    /// Layers panel: the layer being dragged to a new position.
    pub layer_drag: Option<ObjectId>,
    /// Layers panel: the layer whose name is being edited.
    pub renaming: Option<ObjectId>,
    /// The Terrain Editor, when open.
    pub terrain: Option<ui::terrain::TerrainEditor>,
    pub material_lab: Option<ui::material::MaterialLab>,
    pub texture_editor: Option<ui::texture::TextureEditor>,
    /// An object being dragged in the viewport.
    pub grab: Option<viewport::Grab>,
    /// Where the viewport was last drawn (thumbnails are cropped from it).
    pub viewport_rect: egui::Rect,
    pub status: String,
    /// Edit › Preferences…, when open.
    pub preferences: Option<ui::preferences::Preferences>,
    pub uniform_scale: bool,
    /// Seconds of cloud animation.
    pub time: f32,
    /// A ray-traced render showing over the viewport (Render, Ctrl+R).
    pub render: Option<crate::render::RenderView>,
}

impl Default for UiState {
    fn default() -> Self {
        Self {
            tab: Tab::Shapes,
            search: String::new(),
            sky_selected: false,
            group_turn: (0, 0.0),
            layer_drag: None,
            renaming: None,
            terrain: None,
            material_lab: None,
            texture_editor: None,
            grab: None,
            viewport_rect: egui::Rect::NOTHING,
            status: String::new(),
            preferences: None,
            uniform_scale: true,
            time: 0.0,
            render: None,
        }
    }
}

pub struct App {
    pub doc: Doc,
    /// The `.vybe` file: its path, saved state, recent files and dialogs.
    pub file: document::FileState,
    /// The status strip's progress bar, and the slow action running under it.
    pub progress: progress::Progress,
    pub library: Library,
    pub ui_state: UiState,
    /// File › Export Image… settings and progress.
    pub export: export::Export,
    /// File › Import Bryce 3D CD… window.
    pub disc: disc::DiscImport,
    /// `--export`: render to an image and quit.
    pub auto_export: Option<export::AutoExport>,
    pub gpu_ok: bool,
    /// The user's preferences.
    pub settings: Settings,
    /// Them as last put into effect, and as last written to disk.
    applied: Settings,
    written: Settings,
    settings_file: Option<PathBuf>,
    /// The crash-recovery copy of unsaved work.
    pub autosave: recovery::Autosave,
    /// What the desktop wanted when last asked (Linux).
    desktop_theme: Option<egui::Theme>,
}

/// Takes on the chosen theme; egui also puts the title bar in it.
fn set_theme(ctx: &egui::Context, choice: ThemeChoice, desktop: Option<egui::Theme>) {
    let told_by_window = !cfg!(target_os = "linux");
    ctx.set_theme(appearance::preference(choice, desktop, told_by_window));
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>, settings: Settings) -> Self {
        let gpu_ok = cc
            .wgpu_render_state
            .as_ref()
            .map(|rs| crate::renderer::init(rs, settings.antialiasing, settings.shadow_size))
            .is_some();
        ui::theme::apply(&cc.egui_ctx);
        let desktop_theme = appearance::desktop_theme();
        set_theme(&cc.egui_ctx, settings.theme, desktop_theme);
        cc.egui_ctx.set_zoom_factor(settings.ui_scale);
        let mut app = Self {
            doc: Doc::default(),
            file: document::FileState::with_recent(
                cc.storage.and_then(|s| s.get_string(RECENT_KEY)),
            ),
            library: Library::default(),
            ui_state: UiState::default(),
            progress: progress::Progress::default(),
            export: export::Export::default(),
            disc: disc::DiscImport::default(),
            auto_export: None,
            gpu_ok,
            applied: settings.clone(),
            written: settings.clone(),
            settings,
            settings_file: crate::settings::settings_path(),
            autosave: recovery::Autosave::new(crate::settings::config_dir()),
            desktop_theme,
        };
        app.export.set_default_size(app.settings.export_preset);
        app.doc.history.set_limit(app.settings.undo_steps);
        app.load_library(
            &cc.egui_ctx,
            library::find_data_dir(app.settings.library_dir.as_deref()),
        );
        if !app.library.skies.is_empty() {
            app.select_sky(0, 0);
        }
        // A fresh document starts out "saved"; anything added from here on is a change.
        app.doc.history.reset(&app.doc.scene);
        app.mark_saved();
        for f in library::startup_files() {
            if is_document(&f) {
                app.open(&f);
            } else {
                app.add_file(&f);
            }
        }
        // Frame imported files; an opened project or Bryce scene keeps its camera.
        if !app.doc.scene.objects.is_empty()
            && app.file.path.is_none()
            && app.file.opened_from.is_none()
        {
            app.doc.scene.selected = None;
            app.frame_selected();
        }
        // `--material "<preset name>"` puts that material on the objects from the command line,
        // or on a new sphere, to compare with Bryce's preview of it.
        if let Some(want) = library::option("--material") {
            match library::find_by_name(&app.library.materials, &want) {
                Some((l, i)) => {
                    if app.doc.scene.objects.is_empty() {
                        app.add_primitive(Primitive::Sphere);
                        app.frame_selected();
                    }
                    let ids: Vec<_> = app.doc.scene.objects.iter().map(|o| o.id).collect();
                    for id in ids {
                        app.doc.scene.selected = Some(id);
                        app.apply_material(l, i);
                    }
                    app.doc.scene.selected = None;
                }
                None => app.ui_state.status = format!("No material preset named \"{want}\""),
            }
        }
        // `--sky "<preset name>"` starts with that preset, its settings open.
        if let Some(want) = library::option("--sky") {
            match library::find_by_name(&app.library.skies, &want) {
                Some((l, i)) => {
                    app.select_sky(l, i);
                    app.ui_state.sky_selected = true;
                }
                None => app.ui_state.status = format!("No sky preset named \"{want}\""),
            }
        }
        app.auto_export = export::AutoExport::from_args();
        // A scripted export, or files to open, aren't the moment to ask about old work.
        if app.auto_export.is_some() || !library::startup_files().is_empty() {
            app.autosave.ask_later();
        }
        if std::env::args().any(|a| a == "--face-sun") {
            app.face_sun();
        }
        app
    }

    /// Loads the Bryce library in `dir` (skies, model and terrain lists), or clears it.
    fn load_library(&mut self, ctx: &egui::Context, dir: Option<PathBuf>) {
        let (skies, mut errors) = dir.as_deref().map(library::load_skies).unwrap_or_default();
        let (materials, material_errors) = dir
            .as_deref()
            .map(library::load_materials)
            .unwrap_or_default();
        errors.extend(material_errors);
        let (models, model_errors) = dir
            .as_deref()
            .map(library::load_model_libraries)
            .unwrap_or_default();
        errors.extend(model_errors);
        let examples = dir
            .as_deref()
            .map(|d| import::example_scenes(&d.join("cd")))
            .unwrap_or_default();
        let assets = dir
            .as_deref()
            .map(|d| import::scan(&d.join("cd")))
            .unwrap_or_default();
        let status = if skies.is_empty() {
            "No Bryce library yet: use File › Import Bryce 3D CD… for its skies, materials, \
             models and terrains"
                .to_owned()
        } else {
            let count = |k| assets.iter().filter(|a: &&Asset| a.kind == k).count();
            let library_count = |libs: &[ModelLibrary], terrain: bool| {
                libs.iter()
                    .flat_map(|l| &l.presets)
                    .filter(|p| p.terrain == terrain)
                    .count()
            };
            format!(
                "Loaded {} skies, {} materials, {} models and {} terrain maps",
                skies.iter().map(|l| l.presets.len()).sum::<usize>(),
                materials.iter().map(|l| l.presets.len()).sum::<usize>(),
                count(AssetKind::Model) + library_count(&models, false),
                count(AssetKind::Terrain) + library_count(&models, true),
            )
        };
        self.ui_state.status = errors
            .first()
            .map(|e| format!("{status} (problem: {e})"))
            .unwrap_or(status);
        let tables = dir.as_deref().and_then(library::load_texture_tables);
        // The scene's sky refers to its preset by name, so it stays linked across reloads.
        self.library = Library {
            moon: dir.as_deref().and_then(library::load_moon),
            textures: textures::TextureBakes::new(
                tables.unwrap_or_else(vybe_materials::Tables::fallback),
            ),
            sky_thumbs: ui::preset_thumbnails(ctx, "sky", &skies),
            material_thumbs: ui::preset_thumbnails(ctx, "material", &materials),
            library_model_thumbs: ui::preset_thumbnails(ctx, "model", &models),
            models,
            skies,
            materials,
            assets,
            examples,
            cache: AssetCache::new(dir),
            ..Library::default()
        };
    }

    /// Switches to a freshly imported library. An untouched new document also gets its first sky.
    pub(crate) fn use_library(&mut self, ctx: &egui::Context, dir: PathBuf) {
        self.load_library(ctx, Some(dir));
        self.reattach_textures();
        if self.doc.scene.sky.is_none() && !self.library.skies.is_empty() {
            let untouched = !self.is_dirty();
            self.select_sky(0, 0);
            if untouched {
                self.doc.history.reset(&self.doc.scene);
                self.mark_saved();
            }
        }
    }

    /// Gives the open document the textures and pictures its materials were missing before
    /// there was a library. Not an edit: nothing to undo or save.
    fn reattach_textures(&mut self) {
        let Library {
            materials,
            skies,
            cache,
            ..
        } = &mut self.library;
        let mut attach = |scene: &mut Scene| {
            library::restore_pictures(scene, materials);
            library::restore_clouds(scene, skies);
            project::attach_scene_textures(scene, cache);
        };
        attach(&mut self.doc.scene);
        attach(&mut self.file.saved);
        self.doc.history.amend(attach);
    }

    /// Replaces the scene's sky with a copy of a library preset.
    pub(crate) fn select_sky(&mut self, library: usize, index: usize) {
        let lib = &self.library.skies[library];
        self.doc.scene.sky = Some(SceneSky::from_preset(&lib.name, &lib.presets[index]));
    }

    /// Gives the selected object a copy of a library material. Returns false when nothing (or
    /// only a locked layer) is selected.
    pub(crate) fn apply_material(&mut self, library: usize, index: usize) -> bool {
        let lib = &self.library.materials[library];
        let preset = &lib.presets[index];
        let Some(o) = self.doc.scene.selected_object().filter(|o| !o.locked) else {
            return false;
        };
        let (id, plane) = (o.id, o.plane_kind());
        let what = o
            .group
            .as_ref()
            .map_or_else(|| o.name.clone(), |g| g.name.clone());
        // On a model it covers every part.
        for m in self.doc.scene.members(id) {
            if let Some(o) = self.doc.scene.get_mut(m) {
                o.material = ObjectMaterial::from_preset(&lib.name, preset);
            }
        }
        let label = vybe_core::names::preset_label(&lib.name, index, &preset.name);
        self.ui_state.status = match library::material_tip(&lib.name, preset, plane) {
            Some(tip) => format!("{what} is now {label}. {tip}"),
            None => format!("{what} is now {label}"),
        };
        true
    }

    fn add_object(&mut self, mut o: Object) {
        o.position = place_beside(&self.doc.scene, o.clone(), self.doc.camera.drop_point());
        self.ui_state.status = format!("Added {} ({} triangles)", o.name, o.mesh.triangle_count());
        self.doc.scene.add(o);
        self.ui_state.sky_selected = false;
    }

    pub(crate) fn add_primitive(&mut self, p: Primitive) {
        let mesh = self.library.cache.primitive(p);
        let mut o = Object::new(p.name(), mesh, scene::DEFAULT_OBJECT_SCALE);
        o.source = Source::Primitive(p);
        if matches!(p, Primitive::Disc | Primitive::Square) {
            o.position.y = scene::FLAT_SHAPE_LIFT;
        }
        self.add_object(o);
    }

    /// Adds an infinite plane at its usual height, in the library's first material made for it
    /// (clouds for a cloud plane, water for a water plane) when there is one.
    pub(crate) fn add_plane(&mut self, kind: PlaneKind) {
        let mut o = Object::plane(kind);
        if let Some((l, i)) = library::plane_preset(&self.library.materials, kind) {
            let lib = &self.library.materials[l];
            o.material = ObjectMaterial::from_preset(&lib.name, &lib.presets[i]);
        }
        self.ui_state.status = format!("Added {}", o.name);
        self.doc.scene.add(o);
        self.ui_state.sky_selected = false;
    }

    /// Adds a new hill and opens the Terrain Editor on it.
    pub(crate) fn add_new_terrain(&mut self) {
        /// The resolution Bryce gives a new terrain.
        const SIZE: usize = import::TERRAIN_GRID;
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos() as u64);
        let terrain = Terrain::random(SIZE, seed);
        let mut o = Object::new("Terrain", terrain.mesh(), 1.0);
        o.source = Source::Terrain(Arc::new(terrain));
        o.scale = import::TERRAIN_SCALE;
        o.drop_to_ground();
        self.add_object(o);
        self.edit_terrain();
    }

    /// Opens the Terrain Editor on the selected object.
    pub(crate) fn edit_terrain(&mut self) {
        self.ui_state.terrain = self.doc.scene.selected.map(ui::terrain::TerrainEditor::new);
    }

    /// Takes a terrain's heights from a picture file.
    pub(crate) fn load_heights(&mut self, ctx: &egui::Context, id: ObjectId, path: &Path) {
        let Some(mut t) = self
            .doc
            .scene
            .get(id)
            .and_then(ui::terrain::terrain_of)
            .map(|t| (*t).clone())
        else {
            return;
        };
        let path = path.to_path_buf();
        self.start_job(ctx, "Reading the picture", move || {
            let read = vybe_core::terrain::read_picture(&path).map(|(map, w, h)| {
                t.set_picture(&map, w, h);
                (t.mesh(), t)
            });
            Box::new(move |app: &mut App| match read {
                Ok((mesh, t)) => app.put_terrain(id, t, mesh),
                Err(e) => app.file.error = Some(e.chain()),
            })
        });
    }

    /// Reshapes the terrain `id` in the background with `change`.
    pub(crate) fn reshape_terrain(
        &mut self,
        ctx: &egui::Context,
        id: ObjectId,
        label: &str,
        mut terrain: Terrain,
        change: impl FnOnce(&mut Terrain) + Send + 'static,
    ) {
        self.start_job(ctx, label, move || {
            change(&mut terrain);
            let mesh = terrain.mesh();
            Box::new(move |app: &mut App| app.put_terrain(id, terrain, mesh))
        });
    }

    fn put_terrain(&mut self, id: ObjectId, terrain: Terrain, mesh: Arc<Mesh>) {
        if let Some(o) = self.doc.scene.get_mut(id) {
            o.source = Source::Terrain(Arc::new(terrain));
            o.mesh = mesh;
        }
    }

    /// [`App::add_file`], reading the file in the background.
    pub(crate) fn add_file_in_background(&mut self, ctx: &egui::Context, path: &Path) {
        let path = path.to_path_buf();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let label = format!("Importing {name}");
        self.start_job(ctx, label, move || {
            // A file that can't be read is read again by `add_file`, which says why.
            let mesh = import::load(&path).ok();
            Box::new(move |app: &mut App| {
                if let Some(mesh) = mesh {
                    app.library.cache.offer(path.clone(), mesh);
                }
                app.add_file(&path);
            })
        });
    }

    pub(crate) fn add_file(&mut self, path: &Path) {
        match self.library.cache.load(path) {
            Ok(mesh) => {
                let name = path
                    .file_stem()
                    .map(|s| s.to_string_lossy().trim().to_owned())
                    .unwrap_or_else(|| "Object".into());
                let mut o = if import::kind_of(path) == Some(AssetKind::Terrain) {
                    let mut o = Object::new(name, mesh, 1.0);
                    o.scale = import::TERRAIN_SCALE; // terrains aren't square: set per axis
                    o.drop_to_ground();
                    o
                } else {
                    Object::new(name, mesh, scene::DEFAULT_OBJECT_SCALE)
                };
                o.source = self.library.cache.source_for(path);
                self.add_object(o);
            }
            Err(e) => {
                self.ui_state.status = format!("Couldn't import {}: {}", path.display(), e.chain());
            }
        }
    }

    /// Adds a model from an object library in the middle of the world, as one layer.
    pub(crate) fn add_library_model(&mut self, ctx: &egui::Context, library: usize, index: usize) {
        let lib = &self.library.models[library];
        let model = &lib.presets[index];
        let (path, id, name) = (lib.file.clone(), model.id, model.name.clone());
        let file = self.library.cache.source_for(&path);
        self.start_job(ctx, format!("Adding {name}"), move || {
            let read = br3::read_model(&path, id, &file);
            Box::new(move |app: &mut App| match read {
                Ok(parts) if !parts.is_empty() => {
                    app.doc.scene.add_group(&name, parts);
                    app.ui_state.sky_selected = false;
                    app.ui_state.status = format!("Added {name}");
                    app.frame_selected();
                }
                Ok(_) => app.ui_state.status = "That model is empty".into(),
                Err(e) => app.file.error = Some(e.chain()),
            })
        });
    }

    /// Frames the selected object, or everything visible.
    pub(crate) fn frame_selected(&mut self) {
        let bounds = match self.doc.scene.selected_object() {
            Some(o) => self.doc.scene.group_bounds(o.id),
            None => self.doc.scene.visible_bounds(),
        };
        if let Some((lo, hi)) = bounds {
            self.doc.camera.frame_bounds(lo, hi);
        }
    }

    /// Turns the camera, level, towards the sun (Bryce's sky previews are framed this way).
    pub(crate) fn face_sun(&mut self) {
        let dir = self.sun_dir();
        self.doc.camera.face(dir);
    }

    pub(crate) fn select_object(&mut self, id: Option<ObjectId>) {
        self.doc.scene.selected = id;
        if id.is_some() {
            self.ui_state.sky_selected = false;
        }
    }

    pub(crate) fn open_preferences(&mut self, ctx: &egui::Context) {
        self.ui_state.preferences = Some(ui::preferences::Preferences::open(ctx));
    }

    /// Puts changed preferences into effect, and remembers them.
    fn apply_settings(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let (new, old) = (self.settings.clone(), self.applied.clone());
        // Asked again when the window comes back, as it does after the system's menus,
        // and when "System" is chosen.
        let back = ctx.input(|i| {
            i.events
                .iter()
                .any(|e| matches!(e, egui::Event::WindowFocused(true)))
        });
        if new.theme == ThemeChoice::System && (back || old.theme != new.theme) {
            self.desktop_theme = appearance::desktop_theme();
        }
        set_theme(ctx, new.theme, self.desktop_theme);
        if new.ui_scale != old.ui_scale {
            ctx.set_zoom_factor(new.ui_scale);
        } else if ctx.zoom_factor() != new.ui_scale {
            // Ctrl + and Ctrl − change it too.
            let range = crate::settings::UI_SCALE_RANGE;
            let zoom = ctx.zoom_factor().clamp(*range.start(), *range.end());
            ctx.set_zoom_factor(zoom);
            self.settings.ui_scale = zoom;
        }
        if (new.antialiasing, new.shadow_size) != (old.antialiasing, old.shadow_size)
            && let Some(rs) = frame.wgpu_render_state()
        {
            crate::renderer::init(rs, new.antialiasing, new.shadow_size);
        }
        if new.undo_steps != old.undo_steps {
            self.doc.history.set_limit(new.undo_steps);
        }
        if new.export_preset != old.export_preset {
            self.export.set_default_size(new.export_preset);
        }
        if new.export_dir != old.export_dir {
            self.export.dir = None;
        }
        if new.library_dir != old.library_dir {
            match library::find_data_dir(new.library_dir.as_deref()) {
                Some(dir) => self.use_library(ctx, dir),
                None => self.load_library(ctx, None),
            }
        }
        self.applied = self.settings.clone();
        // Not while a slider is being dragged, and never for a scripted export.
        if !ctx.input(|i| i.pointer.any_down()) && self.auto_export.is_none() {
            self.write_settings();
        }
    }

    fn write_settings(&mut self) {
        if self.settings == self.written {
            return;
        }
        if let Some(path) = &self.settings_file
            && let Err(e) = self.settings.save(path)
        {
            self.ui_state.status = format!("Couldn't save your preferences: {e}");
        }
        // Tried once; a broken folder isn't retried every frame.
        self.written = self.settings.clone();
    }

    fn shortcuts(&mut self, ctx: &egui::Context) {
        // Nothing changes under a running export.
        if self.export.busy() {
            return;
        }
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
            } else if pressed(M::COMMAND, Key::R) {
                self.start_render(ctx);
            } else if pressed(M::COMMAND, Key::Comma) {
                self.open_preferences(ctx);
            } else if pressed(M::COMMAND, Key::Q) {
                self.command(Command::Intent(Intent::Quit));
            }
        }
        if self.file.confirm.is_some()
            || self.ui_state.preferences.is_some()
            || self.autosave.asking()
            || self.file.error.is_some()
            || self.export.open
            || self.disc.open
        {
            return; // A dialog is up: leave the scene alone.
        }
        if ctx.egui_wants_keyboard_input() {
            return;
        }
        self.arrow_keys(ctx);
        use egui::{Key, KeyboardShortcut as S, Modifiers as M};
        let pressed = |m, k| ctx.input_mut(|i| i.consume_shortcut(&S::new(m, k)));
        if pressed(M::COMMAND | M::SHIFT, Key::Z) || pressed(M::COMMAND, Key::Y) {
            self.doc.history.redo(&mut self.doc.scene);
        }
        if pressed(M::COMMAND, Key::Z) {
            self.doc.history.undo(&mut self.doc.scene);
        }
        if pressed(M::COMMAND, Key::D) {
            self.doc.scene.duplicate_selected();
        }
        if pressed(M::NONE, Key::Delete) || pressed(M::NONE, Key::Backspace) {
            self.doc.scene.delete_selected();
        }
        if pressed(M::NONE, Key::F) {
            self.frame_selected();
        }
        if pressed(M::NONE, Key::Escape) && !self.close_render() {
            self.doc.scene.selected = None;
            self.ui_state.sky_selected = false;
        }
    }
}

impl eframe::App for App {
    fn raw_input_hook(&mut self, _ctx: &egui::Context, input: &mut egui::RawInput) {
        if self.progress.busy() {
            input.events.retain(progress::allowed_while_busy);
            input.dropped_files.clear();
        }
    }

    fn save(&mut self, storage: &mut dyn eframe::Storage) {
        storage.set_string(RECENT_KEY, self.file.recent_text());
    }

    /// A clean quit: the recovery copy has done its job.
    fn on_exit(&mut self) {
        if self.auto_export.is_none() {
            self.write_settings();
        }
        self.autosave.remove();
    }

    fn ui(&mut self, ui: &mut egui::Ui, frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        if self.settings.animate_clouds {
            // A long stall (the window was hidden, a dialog was open) shouldn't make clouds jump.
            const MAX_STEP: f32 = 0.1;
            self.ui_state.time += ctx.input(|i| i.stable_dt).min(MAX_STEP);
            ctx.request_repaint();
        }
        let dropped = ctx.input(|i| i.raw.dropped_files.clone());
        let exporting = self.export.busy();
        for f in dropped.into_iter().filter(|_| !exporting) {
            let p = f.path().to_path_buf();
            if is_document(&p) {
                self.command(document::Command::Intent(document::Intent::Open(Some(p))));
            } else {
                self.add_file_in_background(&ctx, &p);
            }
        }
        self.job_frame();
        self.shortcuts(&ctx);
        for (path, mesh) in self.library.model_thumbs.poll(&ctx) {
            self.library.cache.offer(path, mesh);
        }
        // Terrain meshes are big (~2 MB each): load them again when one is added.
        self.library.terrain_thumbs.poll(&ctx);
        let lib = &mut self.library;
        lib.textures
            .update(&ctx, &self.doc.scene, &lib.materials, false);
        self.render_frame();

        egui::Panel::top("menu").show(ui, |ui| self.menu_bar(ui));
        egui::Panel::bottom("status").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.weak(&self.ui_state.status);
                self.progress_bar(ui);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.weak(format!(
                        "{} layers · {} triangles",
                        self.doc.scene.layers().len() + 1,
                        self.doc
                            .scene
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
            .default_size(ui::theme::LIBRARY_WIDTH)
            .frame(ui::theme::panel_frame(ui.visuals()))
            .show(ui, |ui| self.library_panel(ui));
        egui::Panel::right("inspector")
            .resizable(true)
            .default_size(ui::theme::INSPECTOR_WIDTH)
            .frame(ui::theme::panel_frame(ui.visuals()))
            .show(ui, |ui| {
                // Photoshop-style stack: Properties on top, Layers below.
                egui::Panel::bottom("layers")
                    .resizable(true)
                    .default_size(ui::theme::LAYERS_HEIGHT)
                    .min_size(ui::theme::LAYERS_MIN_HEIGHT)
                    .frame(egui::Frame::NONE)
                    .show(ui, |ui| self.layers_panel(ui));
                self.properties_panel(ui);
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::NONE)
            .show(ui, |ui| self.viewport(ui));

        if self.doc.scene.selected.is_some() {
            self.ui_state.sky_selected = false;
        }
        let (pointer_down, typing) = (
            ctx.input(|i| i.pointer.any_down()),
            ctx.egui_wants_keyboard_input(),
        );
        if scene::edit_settled(pointer_down, typing) {
            self.doc.history.settle(&self.doc.scene);
        }
        self.terrain_window(&ctx);
        self.material_window(&ctx);
        self.texture_window(&ctx);
        // Last, so their dialogs draw over everything.
        self.export_frame(&ctx, frame);
        self.auto_export_frame(&ctx, frame);
        self.disc_import_frame(&ctx);
        self.preferences_window(&ctx, frame);
        self.document_frame(&ctx, frame);
        self.recovery_frame(&ctx);
        self.apply_settings(&ctx, frame);
    }
}

const RECENT_KEY: &str = "recent_files";

/// A preset's label, given where it is in its library (if it was found there).
fn label(at: Option<(usize, usize)>, preset: &vybe_core::project::PresetRef) -> String {
    match at {
        Some((_, i)) => vybe_core::names::preset_label(&preset.library, i, &preset.name),
        None => vybe_core::names::meaningful(&preset.name)
            .unwrap_or(&preset.library)
            .to_owned(),
    }
}

/// Where to put a new object near `at` (x/z; its height is kept): stepped sideways until it
/// doesn't overlap anything visible already there.
fn place_beside(scene: &Scene, mut o: Object, at: Vec3) -> Vec3 {
    /// Give up looking for a free spot after this many steps.
    const MAX_STEPS: usize = 64;
    /// Each step moves a bit over half the object's width, plus a small gap.
    const STEP: f32 = 0.55;
    const GAP: f32 = 2.0;
    o.position.x = at.x;
    o.position.z = at.z;
    for _ in 0..MAX_STEPS {
        let (lo, hi) = o.bounds();
        let overlaps = scene.objects.iter().filter(|x| x.visible).any(|x| {
            let (a, b) = x.bounds();
            lo.x < b.x && hi.x > a.x && lo.z < b.z && hi.z > a.z
        });
        if !overlaps {
            break;
        }
        o.position.x += (hi.x - lo.x) * STEP + GAP;
    }
    o.position
}

/// A file that opens as a document (a project or a Bryce scene) rather than being added as a
/// layer.
fn is_document(p: &Path) -> bool {
    vybe_core::br3::is_scene(p)
        || p.extension()
            .is_some_and(|e| e.eq_ignore_ascii_case(vybe_core::project::EXTENSION))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presets_without_real_names_are_labelled_by_library_and_number() {
        let r = |name: &str| vybe_core::project::PresetRef {
            library: "Sky 10".into(),
            name: name.into(),
            id: None,
        };
        assert_eq!(label(Some((4, 2)), &r("Untitled Preset")), "Sky 10 · 3");
        assert_eq!(label(Some((4, 2)), &r("Dusk")), "Dusk");
        // Not in the library (it was removed): the name if it has one, else the library.
        assert_eq!(label(None, &r("Dusk")), "Dusk");
        assert_eq!(label(None, &r("Untitled Preset")), "Sky 10");
    }

    #[test]
    fn projects_and_bryce_scenes_open_as_documents() {
        assert!(is_document(Path::new("a/b.vybe")));
        assert!(is_document(Path::new("a/Lava lake.BR3")));
        assert!(!is_document(Path::new("a/model.obj")));
        assert!(!is_document(Path::new("a/noext")));
    }

    #[test]
    fn new_objects_step_aside_from_visible_ones() {
        let mut s = Scene::default();
        let cube = |x: f32| {
            let mut o = Object::new("Cube", Primitive::Cube.mesh(), scene::DEFAULT_OBJECT_SCALE);
            o.position.x = x;
            o
        };
        let at = Vec3::new(0.0, 0.0, 5.0);
        // An empty spot: placed exactly there, keeping its own height.
        let p = place_beside(&s, cube(0.0), at);
        assert_eq!((p.x, p.z), (0.0, 5.0));
        assert_eq!(p.y, cube(0.0).position.y);
        // Occupied: moved along x until it clears the object there.
        s.add(cube(0.0));
        let p = place_beside(&s, cube(0.0), at);
        assert!(p.x >= 20.0, "overlaps at x = {}", p.x);
        assert_eq!(p.z, 5.0);
        // Hidden objects don't count.
        s.objects[0].visible = false;
        assert_eq!(place_beside(&s, cube(0.0), at).x, 0.0);
    }
}
