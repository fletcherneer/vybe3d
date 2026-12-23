//! The document workflow around `.vybe` files: New, Open…, Open Recent, Save, Save As…, Revert,
//! Import…, and the "save changes?" guard in front of anything that would discard edits (closing
//! the window included). It follows the conventions of desktop creative apps: the title bar shows
//! the file name with `*` when there are unsaved changes, and dialogs are the system's own.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui;
use glam::Vec3;

use crate::mesh::{Mesh, Primitive};
use crate::project::{self, CameraDoc, PresetRef, SkyDoc, Thumbnail};
use crate::scene::{Object, Scene, Source};
use crate::{App, Camera, CurrentSky, default_sun, import};

const MAX_RECENT: usize = 10;
const THUMB_WIDTH: usize = 320;
/// Frames to wait for the viewport screenshot before saving without a thumbnail.
const THUMB_TIMEOUT: u32 = 30;

/// Something that would replace or close the current document.
#[derive(Clone, Debug)]
pub enum Intent {
    New,
    /// Open a file; `None` asks with the Open dialog.
    Open(Option<PathBuf>),
    Revert,
    Quit,
}

/// Menu items and shortcuts queue one of these; `App::process_file_command` runs it with the
/// window at hand (file dialogs are parented to it).
#[derive(Clone, Debug)]
pub enum Command {
    Intent(Intent),
    Save,
    SaveAs,
    Import,
    /// Ask where to save the image set up in the Export Image dialog.
    ExportImage,
    /// Pick a Bryce 3D disc image to import.
    PickDiscImage,
    /// Pick a mounted Bryce 3D disc (or a copy of it) to import.
    PickDiscFolder,
}

enum DialogPurpose {
    Open,
    SaveAs(Option<Intent>),
    Import,
    ExportImage,
    DiscImage,
    DiscFolder,
}

/// A native file dialog running on its own thread, so the window keeps painting meanwhile.
pub struct Dialog {
    purpose: DialogPurpose,
    result: Receiver<Option<PathBuf>>,
}

/// A save waiting for its thumbnail.
pub struct PendingSave {
    path: PathBuf,
    then: Option<Intent>,
    shot: Receiver<Arc<egui::ColorImage>>,
    frames: u32,
}

/// What the document looked like when last saved or opened; anything else counts as unsaved.
#[derive(Default)]
pub struct Saved {
    objects: Vec<Object>,
    sky: Option<SkyDoc>,
}

/// Document state kept on `App`.
#[derive(Default)]
pub struct Document {
    /// Where the document lives; `None` until first saved.
    pub path: Option<PathBuf>,
    pub saved: Saved,
    pub recent: Vec<PathBuf>,
    recent_thumbs: std::collections::HashMap<PathBuf, Option<egui::TextureHandle>>,
    pub command: Option<Command>,
    /// The "save changes?" question being asked, and what happens after it.
    pub confirm: Option<Intent>,
    dialog: Option<Dialog>,
    pending_save: Option<PendingSave>,
    /// A problem to report in a dialog.
    pub error: Option<String>,
    /// Library assets a just-opened project couldn't find.
    pub missing: Vec<String>,
    /// Set once the user has agreed to quit.
    allow_close: bool,
    title: String,
}

impl Document {
    pub fn display_name(&self) -> String {
        self.path
            .as_deref()
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".into())
    }

    /// A save is waiting for the viewport screenshot: draw the scene without overlays.
    pub fn capturing(&self) -> bool {
        self.pending_save.is_some()
    }

    pub fn busy(&self) -> bool {
        self.dialog.is_some() || self.pending_save.is_some()
    }

    /// A new untitled document, with the recent-files list saved from the last session.
    pub fn with_recent(saved: Option<String>) -> Self {
        Self {
            recent: saved.map(|t| Self::load_recent(&t)).unwrap_or_default(),
            ..Self::default()
        }
    }

    pub fn load_recent(text: &str) -> Vec<PathBuf> {
        text.lines()
            .filter(|l| !l.trim().is_empty())
            .map(PathBuf::from)
            .take(MAX_RECENT)
            .collect()
    }

    pub fn recent_text(&self) -> String {
        self.recent
            .iter()
            .map(|p| p.to_string_lossy())
            .collect::<Vec<_>>()
            .join("\n")
    }

    fn remember(&mut self, path: &Path) {
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        self.recent.retain(|p| *p != path);
        self.recent.insert(0, path.clone());
        self.recent.truncate(MAX_RECENT);
        self.recent_thumbs.remove(&path);
    }
}

/// Resolves the geometry a project refers to through the app's caches.
struct AppAssets<'a> {
    data_dir: Option<&'a Path>,
    meshes: &'a mut std::collections::HashMap<PathBuf, Arc<Mesh>>,
    primitives: &'a mut std::collections::HashMap<&'static str, Arc<Mesh>>,
}

impl project::Assets for AppAssets<'_> {
    fn primitive(&mut self, p: Primitive) -> Arc<Mesh> {
        self.primitives
            .entry(p.name())
            .or_insert_with(|| p.mesh())
            .clone()
    }

    fn library(&mut self, rel: &str) -> anyhow::Result<Arc<Mesh>> {
        let dir = self
            .data_dir
            .ok_or_else(|| anyhow::anyhow!("no Bryce library is set up"))?;
        let path = safe_join(dir, rel)?;
        if let Some(m) = self.meshes.get(&path) {
            return Ok(m.clone());
        }
        let m = import::load(&path)?;
        self.meshes.insert(path, m.clone());
        Ok(m)
    }
}

/// Joins a project-supplied relative path onto `dir`, refusing anything that could escape it.
fn safe_join(dir: &Path, rel: &str) -> anyhow::Result<PathBuf> {
    let rel = Path::new(rel);
    anyhow::ensure!(
        !rel.as_os_str().is_empty()
            && rel
                .components()
                .all(|c| matches!(c, std::path::Component::Normal(_))),
        "unsafe asset path {}",
        rel.display()
    );
    Ok(dir.join(rel))
}

/// `path` with a `.vybe` extension (Save As accepts names typed without one).
fn with_extension(mut path: PathBuf) -> PathBuf {
    let ok = path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(project::EXTENSION));
    if !ok {
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(".");
        name.push(project::EXTENSION);
        path.set_file_name(name);
    }
    path
}

impl App {
    // ------------------------------------------------------------ state

    /// The sky as a project stores it.
    pub(crate) fn sky_doc(&self) -> Option<SkyDoc> {
        let cur = self.current.as_ref()?;
        Some(SkyDoc {
            preset: cur.origin.map(|(l, i)| PresetRef {
                library: self.libraries[l].name.clone(),
                name: self.libraries[l].presets[i].name.clone(),
            }),
            sky: cur.sky.clone(),
            sun: cur.sun.clone(),
        })
    }

    pub(crate) fn is_dirty(&self) -> bool {
        self.scene.objects != self.doc.saved.objects || self.sky_doc() != self.doc.saved.sky
    }

    pub(crate) fn mark_saved(&mut self) {
        self.doc.saved = Saved {
            objects: self.scene.objects.clone(),
            sky: self.sky_doc(),
        };
    }

    /// Where an imported file's geometry should come from when the project is reopened.
    pub(crate) fn source_for(&self, path: &Path) -> Source {
        let canon = |p: &Path| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
        if let Some(dir) = &self.data_dir
            && let Ok(rel) = canon(path).strip_prefix(canon(dir))
            && let Some(rel) = rel.to_str()
        {
            return Source::Library(rel.replace('\\', "/"));
        }
        Source::Embedded
    }

    // ------------------------------------------------------------ commands

    /// Asks for a document command from a menu, shortcut or drop.
    pub(crate) fn command(&mut self, c: Command) {
        if self.doc.busy() {
            return;
        }
        self.doc.command = Some(c);
    }

    /// Runs the queued command; called once per frame with the window.
    pub(crate) fn process_file_command(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(c) = self.doc.command.take() else {
            return;
        };
        match c {
            Command::Intent(i) => self.intend(ctx, frame, i),
            Command::Save => self.save(ctx, frame, None),
            Command::SaveAs => self.save_as(ctx, frame, None),
            Command::Import => self.open_dialog(ctx, frame, DialogPurpose::Import),
            Command::ExportImage => self.open_dialog(ctx, frame, DialogPurpose::ExportImage),
            Command::PickDiscImage => self.open_dialog(ctx, frame, DialogPurpose::DiscImage),
            Command::PickDiscFolder => self.open_dialog(ctx, frame, DialogPurpose::DiscFolder),
        }
    }

    /// Does `i`, first asking to save if there are unsaved changes.
    fn intend(&mut self, ctx: &egui::Context, frame: &eframe::Frame, i: Intent) {
        if self.is_dirty() {
            self.doc.confirm = Some(i);
        } else {
            self.perform(ctx, frame, i);
        }
    }

    fn perform(&mut self, ctx: &egui::Context, frame: &eframe::Frame, i: Intent) {
        match i {
            Intent::New => self.new_document(),
            Intent::Open(None) => self.open_dialog(ctx, frame, DialogPurpose::Open),
            Intent::Open(Some(p)) => self.open(&p),
            Intent::Revert => {
                if let Some(p) = self.doc.path.clone() {
                    self.open(&p);
                }
            }
            Intent::Quit => {
                self.doc.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn save(&mut self, ctx: &egui::Context, frame: &eframe::Frame, then: Option<Intent>) {
        match self.doc.path.clone() {
            Some(p) => self.begin_save(ctx, p, then),
            None => self.save_as(ctx, frame, then),
        }
    }

    fn save_as(&mut self, ctx: &egui::Context, frame: &eframe::Frame, then: Option<Intent>) {
        self.open_dialog(ctx, frame, DialogPurpose::SaveAs(then));
    }

    // ------------------------------------------------------------ dialogs

    fn open_dialog(&mut self, ctx: &egui::Context, frame: &eframe::Frame, purpose: DialogPurpose) {
        let dir = self
            .doc
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| {
                self.doc
                    .recent
                    .first()
                    .and_then(|p| p.parent())
                    .map(Path::to_path_buf)
            });
        let dir = match purpose {
            DialogPurpose::ExportImage => self.export.dir.clone().or(dir),
            _ => dir,
        };
        let mut d = rfd::AsyncFileDialog::new().set_parent(frame);
        if let Some(dir) = dir {
            d = d.set_directory(dir);
        }
        let project_filter =
            |d: rfd::AsyncFileDialog| d.add_filter("vybe3d project", &[project::EXTENSION]);
        type Pick = std::pin::Pin<Box<dyn Future<Output = Option<rfd::FileHandle>> + Send>>;
        let task: Pick = match &purpose {
            DialogPurpose::Open => Box::pin(project_filter(d).set_title("Open").pick_file()),
            DialogPurpose::SaveAs(_) => {
                let name = match &self.doc.path {
                    Some(_) => self.doc.display_name(),
                    None => format!("Untitled.{}", project::EXTENSION),
                };
                Box::pin(
                    project_filter(d)
                        .set_title("Save As")
                        .set_file_name(name)
                        .save_file(),
                )
            }
            DialogPurpose::Import => Box::pin(
                d.set_title("Import")
                    .add_filter("Models and terrains", &["obj", "dxf", "tif", "tiff"])
                    .pick_file(),
            ),
            DialogPurpose::ExportImage => {
                let stem = match &self.doc.path {
                    Some(p) => p
                        .file_stem()
                        .map(|s| s.to_string_lossy().into_owned())
                        .unwrap_or_else(|| "Untitled".into()),
                    None => "Untitled".into(),
                };
                Box::pin(
                    d.set_title("Export Image")
                        .add_filter("PNG image", &["png"])
                        .set_file_name(format!("{stem}.png"))
                        .save_file(),
                )
            }
            DialogPurpose::DiscImage => Box::pin(
                d.set_title("Choose your Bryce 3D disc image")
                    .add_filter("Disc images", &["iso", "cdr", "img"])
                    .add_filter("All files", &["*"])
                    .pick_file(),
            ),
            DialogPurpose::DiscFolder => {
                Box::pin(d.set_title("Choose your Bryce 3D disc").pick_folder())
            }
        };
        let (tx, rx) = channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let path = pollster::block_on(task).map(|h| h.path().to_path_buf());
            let _ = tx.send(path);
            ctx.request_repaint();
        });
        self.doc.dialog = Some(Dialog {
            purpose,
            result: rx,
        });
    }

    fn poll_dialog(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(d) = &self.doc.dialog else {
            return;
        };
        let path = match d.result.try_recv() {
            Ok(p) => p,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.doc.error = Some("The file dialog couldn't be shown.".into());
                None
            }
        };
        let purpose = self.doc.dialog.take().expect("checked above").purpose;
        let Some(path) = path else {
            return; // Cancelled.
        };
        match purpose {
            DialogPurpose::Open => self.open(&path),
            DialogPurpose::SaveAs(then) => self.begin_save(ctx, with_extension(path), then),
            DialogPurpose::Import => self.add_file(&path),
            DialogPurpose::ExportImage => self.export_image_to(ctx, frame, path),
            DialogPurpose::DiscImage => {
                self.start_disc_import(ctx, vybe_import::Source::Image(path));
            }
            DialogPurpose::DiscFolder => {
                self.start_disc_import(ctx, vybe_import::Source::Folder(path));
            }
        }
    }

    // ------------------------------------------------------------ save

    /// Asks the window for a screenshot to use as the thumbnail; the file is written when it
    /// arrives (next frame or so).
    fn begin_save(&mut self, ctx: &egui::Context, path: PathBuf, then: Option<Intent>) {
        let (tx, rx) = channel();
        let repaint = ctx.clone();
        ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(
            egui::ScreenshotCallback::new(move |img| {
                let _ = tx.send(img);
                repaint.request_repaint();
            }),
        ));
        ctx.request_repaint();
        self.doc.pending_save = Some(PendingSave {
            path,
            then,
            shot: rx,
            frames: 0,
        });
    }

    fn poll_save(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(p) = &mut self.doc.pending_save else {
            return;
        };
        let shot = match p.shot.try_recv() {
            Ok(img) => Some(img),
            Err(_) if p.frames < THUMB_TIMEOUT => {
                p.frames += 1;
                ctx.request_repaint();
                return;
            }
            Err(_) => None,
        };
        let p = self.doc.pending_save.take().expect("checked above");
        let thumb =
            shot.and_then(|img| crop_thumbnail(&img, self.viewport_rect, ctx.pixels_per_point()));
        self.finish_save(ctx, frame, p.path, thumb, p.then);
    }

    fn finish_save(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        path: PathBuf,
        thumb: Option<Thumbnail>,
        then: Option<Intent>,
    ) {
        let c = &self.camera;
        let doc = project::Project {
            objects: &self.scene.objects,
            sky: self.sky_doc(),
            camera: Some(CameraDoc {
                yaw: c.yaw,
                pitch: c.pitch,
                distance: c.distance,
                target: c.target.to_array(),
                fov_deg: c.fov_deg,
            }),
            thumbnail: thumb.as_ref(),
        };
        match project::save(&path, &doc) {
            Ok(()) => {
                self.doc.path = Some(path.clone());
                self.doc.remember(&path);
                self.mark_saved();
                self.status = format!("Saved {}", self.doc.display_name());
                if let Some(i) = then {
                    self.perform(ctx, frame, i);
                }
            }
            Err(e) => {
                self.doc.error = Some(format!("Couldn't save \"{}\":\n{e:#}", path.display()));
            }
        }
    }

    // ------------------------------------------------------------ open / new

    /// Closes the window without asking about unsaved changes.
    pub(crate) fn quit_now(&mut self, ctx: &egui::Context) {
        self.doc.allow_close = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    pub(crate) fn new_document(&mut self) {
        self.scene = Scene::default();
        self.history.reset(&self.scene);
        self.camera = Camera::default();
        self.current = None;
        if !self.libraries.is_empty() {
            self.select_sky(0, 0);
        }
        self.sky_selected = false;
        self.doc.path = None;
        self.mark_saved();
        self.status = "New document".into();
    }

    pub(crate) fn open(&mut self, path: &Path) {
        let mut assets = AppAssets {
            data_dir: self.data_dir.as_deref(),
            meshes: &mut self.mesh_cache,
            primitives: &mut self.primitive_cache,
        };
        let loaded = match project::load(path, &mut assets) {
            Ok(l) => l,
            Err(e) => {
                self.doc.recent.retain(|p| p != path);
                self.doc.error = Some(format!("Couldn't open \"{}\":\n{e:#}", path.display()));
                return;
            }
        };
        self.scene = Scene::with_objects(loaded.objects);
        self.history.reset(&self.scene);
        self.camera = match loaded.camera {
            Some(c) => Camera {
                yaw: c.yaw,
                pitch: c.pitch,
                distance: c.distance.clamp(2.0, 5000.0),
                target: Vec3::from_array(c.target),
                fov_deg: c.fov_deg.clamp(20.0, 100.0),
            },
            None => Camera::default(),
        };
        self.current = loaded.sky.map(|s| {
            let origin = s
                .preset
                .as_ref()
                .and_then(|r| crate::find_preset(&self.libraries, &r.library, &r.name));
            let mut sun = s.sun;
            if sun.direction.iter().all(|v| *v == 0.0) {
                sun = default_sun();
            }
            CurrentSky {
                origin,
                name: s
                    .preset
                    .map(|r| r.name)
                    .unwrap_or_else(|| "Custom sky".into()),
                sky: s.sky,
                sun,
            }
        });
        self.sky_selected = false;
        self.doc.path = Some(path.to_path_buf());
        self.doc.remember(path);
        self.mark_saved();
        self.doc.missing = loaded.missing;
        self.status = format!("Opened {}", self.doc.display_name());
    }

    // ------------------------------------------------------------ per frame

    /// Polls dialogs and saves, guards window closing, and keeps the title current.
    pub(crate) fn document_frame(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        self.process_file_command(ctx, frame);
        self.poll_dialog(ctx, frame);
        self.poll_save(ctx, frame);

        if ctx.input(|i| i.viewport().close_requested()) && !self.doc.allow_close && self.is_dirty()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !self.doc.busy() {
                self.doc.confirm = Some(Intent::Quit);
            }
        }

        let title = format!(
            "{}{} — vybe3d",
            self.doc.display_name(),
            if self.is_dirty() { "*" } else { "" }
        );
        if title != self.doc.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.doc.title = title;
        }

        self.document_modals(ctx, frame);
    }

    fn document_modals(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if let Some(intent) = self.doc.confirm.clone() {
            let name = self.doc.display_name();
            let mut choice = None;
            let modal = egui::Modal::new(egui::Id::unique("save-changes")).show(ctx, |ui| {
                ui.set_width(360.0);
                ui.heading("Save changes?");
                ui.add_space(6.0);
                ui.label(format!(
                    "Do you want to save the changes you made to \"{name}\"?"
                ));
                ui.weak("Your changes will be lost if you don't save them.");
                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    if ui.button("Don't Save").clicked() {
                        choice = Some(1);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let save = ui.add(
                            egui::Button::new(egui::RichText::new("Save").strong())
                                .fill(crate::ui::ACCENT),
                        );
                        if save.clicked() {
                            choice = Some(0);
                        }
                        if ui.button("Cancel").clicked() {
                            choice = Some(2);
                        }
                    });
                });
                if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    choice = Some(0);
                }
            });
            if modal.should_close() && choice.is_none() {
                choice = Some(2);
            }
            match choice {
                Some(0) => {
                    self.doc.confirm = None;
                    self.save(ctx, frame, Some(intent));
                }
                Some(1) => {
                    self.doc.confirm = None;
                    self.mark_saved(); // Discarded: nothing left to ask about.
                    self.perform(ctx, frame, intent);
                }
                Some(_) => self.doc.confirm = None,
                None => {}
            }
        }

        if let Some(msg) = self.doc.error.clone() {
            let modal = egui::Modal::new(egui::Id::unique("doc-error")).show(ctx, |ui| {
                ui.set_width(400.0);
                ui.heading("Something went wrong");
                ui.add_space(6.0);
                ui.label(msg);
                ui.add_space(10.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.button("OK").clicked()
                })
                .inner
            });
            if modal.inner || modal.should_close() {
                self.doc.error = None;
            }
        }

        if !self.doc.missing.is_empty() {
            let missing = self.doc.missing.clone();
            let modal = egui::Modal::new(egui::Id::unique("missing-assets")).show(ctx, |ui| {
                ui.set_width(440.0);
                ui.heading("Missing library assets");
                ui.add_space(6.0);
                ui.label(
                    "These Bryce library files weren't found, so boxes stand in for them. \
                     Saving keeps the links, so they reappear once the library is available \
                     (run `make extract`, or point vybe3d at it with --data).",
                );
                ui.add_space(6.0);
                egui::ScrollArea::vertical()
                    .max_height(160.0)
                    .show(ui, |ui| {
                        for m in &missing {
                            ui.monospace(m);
                        }
                    });
                ui.add_space(10.0);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.button("OK").clicked()
                })
                .inner
            });
            if modal.inner || modal.should_close() {
                self.doc.missing.clear();
            }
        }
    }

    // ------------------------------------------------------------ menu

    pub(crate) fn file_menu(&mut self, ui: &mut egui::Ui) {
        let busy = self.doc.busy();
        let item = |ui: &mut egui::Ui, label: &str, shortcut: &str, enabled: bool| {
            ui.add_enabled(enabled, egui::Button::new(label).shortcut_text(shortcut))
                .clicked()
        };
        if item(ui, "New", "Ctrl+N", !busy) {
            self.command(Command::Intent(Intent::New));
        }
        if item(ui, "Open…", "Ctrl+O", !busy) {
            self.command(Command::Intent(Intent::Open(None)));
        }
        ui.add_enabled_ui(!busy, |ui| {
            ui.menu_button("Open Recent", |ui| self.recent_menu(ui));
        });
        ui.separator();
        if item(ui, "Save", "Ctrl+S", !busy) {
            self.command(Command::Save);
        }
        if item(ui, "Save As…", "Ctrl+Shift+S", !busy) {
            self.command(Command::SaveAs);
        }
        let can_revert = !busy && self.doc.path.is_some() && self.is_dirty();
        if item(ui, "Revert", "", can_revert) {
            self.command(Command::Intent(Intent::Revert));
        }
        ui.separator();
        if item(ui, "Export Image…", "Ctrl+E", !busy) {
            self.open_export();
        }
        ui.separator();
        if item(ui, "Import…", "Ctrl+I", !busy) {
            self.command(Command::Import);
        }
        if item(ui, "Import Bryce 3D CD…", "", !busy) {
            self.open_disc_import(ui.ctx());
        }
        ui.separator();
        if item(ui, "Quit", "Ctrl+Q", true) {
            self.command(Command::Intent(Intent::Quit));
        }
    }

    fn recent_menu(&mut self, ui: &mut egui::Ui) {
        let recent: Vec<PathBuf> = self
            .doc
            .recent
            .iter()
            .filter(|p| p.exists())
            .cloned()
            .collect();
        if recent.is_empty() {
            ui.add_enabled(false, egui::Button::new("No recent files"));
            return;
        }
        let mut open = None;
        for p in &recent {
            let thumb = self
                .doc
                .recent_thumbs
                .entry(p.clone())
                .or_insert_with(|| {
                    let t = project::read_thumbnail(p)?;
                    let img = egui::ColorImage::from_rgba_unmultiplied(
                        [t.width as usize, t.height as usize],
                        &t.rgba,
                    );
                    Some(ui.ctx().load_texture(
                        format!("recent-{}", p.display()),
                        img,
                        egui::TextureOptions::LINEAR,
                    ))
                })
                .clone();
            let name = p
                .file_name()
                .unwrap_or_default()
                .to_string_lossy()
                .into_owned();
            let resp = ui
                .horizontal(|ui| {
                    let size = egui::vec2(54.0, 36.0);
                    match &thumb {
                        Some(t) => {
                            ui.add(egui::Image::new(t).fit_to_exact_size(size).corner_radius(2));
                        }
                        None => {
                            let (r, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                            ui.painter()
                                .rect_filled(r, 2.0, egui::Color32::from_gray(60));
                        }
                    }
                    ui.add(
                        egui::Button::new(name)
                            .frame(false)
                            .min_size(egui::vec2(180.0, 36.0)),
                    )
                })
                .inner;
            if resp.on_hover_text(p.display().to_string()).clicked() {
                open = Some(p.clone());
                ui.close();
            }
        }
        ui.separator();
        if ui.button("Clear Recent Files").clicked() {
            self.doc.recent.clear();
            self.doc.recent_thumbs.clear();
            ui.close();
        }
        if let Some(p) = open {
            self.command(Command::Intent(Intent::Open(Some(p))));
        }
    }
}

/// Crops the viewport out of a window screenshot and scales it down to a thumbnail.
fn crop_thumbnail(img: &egui::ColorImage, rect: egui::Rect, ppp: f32) -> Option<Thumbnail> {
    let [iw, ih] = img.resolution();
    let x0 = ((rect.left() * ppp).round().max(0.0) as usize).min(iw);
    let y0 = ((rect.top() * ppp).round().max(0.0) as usize).min(ih);
    let x1 = ((rect.right() * ppp).round().max(0.0) as usize).min(iw);
    let y1 = ((rect.bottom() * ppp).round().max(0.0) as usize).min(ih);
    let (w, h) = (x1.checked_sub(x0)?, y1.checked_sub(y0)?);
    if w < 4 || h < 4 {
        return None;
    }
    let tw = THUMB_WIDTH.min(w);
    let th = (h * tw / w).max(1);
    let mut rgba = Vec::with_capacity(tw * th * 4);
    for ty in 0..th {
        let (sy0, sy1) = (
            y0 + ty * h / th,
            (y0 + (ty + 1) * h / th).max(y0 + ty * h / th + 1),
        );
        for tx in 0..tw {
            let (sx0, sx1) = (
                x0 + tx * w / tw,
                (x0 + (tx + 1) * w / tw).max(x0 + tx * w / tw + 1),
            );
            // Box filter over the source pixels this thumbnail pixel covers.
            let mut acc = [0u32; 3];
            let mut n = 0;
            for sy in sy0..sy1.min(ih) {
                for sx in sx0..sx1.min(iw) {
                    let c = img.pixels()[sy * iw + sx];
                    acc[0] += u32::from(c.r());
                    acc[1] += u32::from(c.g());
                    acc[2] += u32::from(c.b());
                    n += 1;
                }
            }
            let n = n.max(1);
            rgba.extend_from_slice(&[
                (acc[0] / n) as u8,
                (acc[1] / n) as u8,
                (acc[2] / n) as u8,
                255,
            ]);
        }
    }
    Some(Thumbnail {
        width: tw as u32,
        height: th as u32,
        rgba,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extension_and_paths() {
        assert_eq!(with_extension("a/b".into()), PathBuf::from("a/b.vybe"));
        assert_eq!(with_extension("a/b.VYBE".into()), PathBuf::from("a/b.VYBE"));
        assert_eq!(
            with_extension("a/b.v2".into()),
            PathBuf::from("a/b.v2.vybe")
        );
        assert!(safe_join(Path::new("d"), "cd/OBJ Models/x.obj").is_ok());
        for bad in ["../x", "/etc/passwd", "cd/../../x", ""] {
            assert!(safe_join(Path::new("d"), bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn thumbnail_crop() {
        let mut img = egui::ColorImage::filled([8, 8], egui::Color32::BLACK);
        for y in 2..6 {
            for x in 2..6 {
                img.pixels_mut()[y * 8 + x] = egui::Color32::WHITE;
            }
        }
        let r = egui::Rect::from_min_max(egui::pos2(1.0, 1.0), egui::pos2(3.0, 3.0));
        let t = crop_thumbnail(&img, r, 2.0).unwrap();
        assert_eq!((t.width, t.height), (4, 4));
        assert!(t.rgba.chunks(4).all(|p| p == [255, 255, 255, 255]));
        assert!(crop_thumbnail(&img, egui::Rect::NOTHING, 1.0).is_none());
    }

    #[test]
    fn recent_list_text() {
        let mut d = Document::default();
        d.remember(Path::new("/nonexistent/a.vybe"));
        d.remember(Path::new("/nonexistent/b.vybe"));
        d.remember(Path::new("/nonexistent/a.vybe"));
        assert_eq!(
            Document::load_recent(&d.recent_text()),
            [
                PathBuf::from("/nonexistent/a.vybe"),
                PathBuf::from("/nonexistent/b.vybe")
            ]
        );
    }
}
