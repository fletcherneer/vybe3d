//! The document workflow around `.vybe` files: New, Open…, Open Recent, Save, Save As…, Revert,
//! Import…, and the "save changes?" guard in front of anything that would discard edits (closing
//! the window included). It follows the conventions of desktop creative apps: the title bar shows
//! the file name with `*` when there are unsaved changes, and dialogs are the system's own.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, channel};

use eframe::egui;
use vybe_core::br3;
use vybe_core::camera::Camera;
use vybe_core::import::{PICTURE_EXTENSIONS, load_picture};
use vybe_core::project::{self, Thumbnail};
use vybe_core::scene::{ObjectId, Scene};

use crate::app::App;
use crate::library;
use crate::task::{Status, Task};
use crate::ui::theme;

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
    /// Pick an image to put on the selected object.
    PickPicture,
    /// Take a terrain's heights from a picture.
    PickHeights(ObjectId),
}

enum DialogPurpose {
    Open,
    SaveAs(Option<Intent>),
    Import,
    ExportImage,
    DiscImage,
    DiscFolder,
    /// The image goes on the object that was selected when it was asked for.
    Picture(ObjectId),
    /// The image gives the terrain its heights.
    Heights(ObjectId),
}

/// A native file dialog running on its own thread, so the window keeps painting meanwhile.
pub struct Dialog {
    purpose: DialogPurpose,
    result: Task<Option<PathBuf>>,
}

/// A save waiting for its thumbnail.
pub struct PendingSave {
    path: PathBuf,
    then: Option<Intent>,
    shot: Receiver<Arc<egui::ColorImage>>,
    frames: u32,
}

/// The file side of the open document, kept on `App`.
#[derive(Default)]
pub struct FileState {
    /// Where the document lives; `None` until first saved.
    pub path: Option<PathBuf>,
    /// The Bryce scene an unsaved document was opened from: it names the document until it's
    /// saved as a project.
    pub opened_from: Option<PathBuf>,
    /// The scene as last saved or opened; any other content counts as unsaved.
    pub saved: Scene,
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

impl FileState {
    pub fn display_name(&self) -> String {
        self.path
            .as_deref()
            .or(self.opened_from.as_deref())
            .and_then(Path::file_name)
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "Untitled".into())
    }

    /// The name Save As offers: the project's, or one made from the Bryce scene's.
    fn save_name(&self) -> String {
        match (&self.path, &self.opened_from) {
            (Some(_), _) => self.display_name(),
            (None, Some(p)) => with_extension(p.with_extension(""))
                .file_name()
                .map_or_else(|| "Untitled".into(), |n| n.to_string_lossy().into_owned()),
            (None, None) => format!("Untitled.{}", project::EXTENSION),
        }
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

/// What a status line says about the objects a Bryce scene had that vybe3d can't show yet:
/// "; not shown yet: 3 terrains, 1 light".
fn skipped_note(skipped: &[(String, &'static str)]) -> String {
    let mut counts: Vec<(&str, usize)> = Vec::new();
    for (_, why) in skipped {
        let kind = match *why {
            w if w.starts_with("terrain") => "terrain",
            w if w.starts_with("mesh") => "mesh",
            w if w.starts_with("infinite slab") => "slab",
            w if w.starts_with("light") => "light",
            _ => "other object",
        };
        match counts.iter_mut().find(|(k, _)| *k == kind) {
            Some((_, n)) => *n += 1,
            None => counts.push((kind, 1)),
        }
    }
    if counts.is_empty() {
        return String::new();
    }
    let parts: Vec<String> = counts
        .iter()
        .map(|(k, n)| match (n, *k) {
            (1, k) => format!("1 {k}"),
            (n, "mesh") => format!("{n} meshes"),
            (n, k) => format!("{n} {k}s"),
        })
        .collect();
    format!("; not shown yet: {}", parts.join(", "))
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

    pub(crate) fn is_dirty(&self) -> bool {
        !self.doc.scene.same_content(&self.file.saved)
    }

    pub(crate) fn mark_saved(&mut self) {
        self.file.saved = self.doc.scene.clone();
    }

    // ------------------------------------------------------------ commands

    /// Asks for a document command from a menu, shortcut or drop.
    pub(crate) fn command(&mut self, c: Command) {
        if self.file.busy() {
            return;
        }
        self.file.command = Some(c);
    }

    /// Runs the queued command; called once per frame with the window.
    pub(crate) fn process_file_command(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(c) = self.file.command.take() else {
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
            Command::PickHeights(id) => {
                self.open_dialog(ctx, frame, DialogPurpose::Heights(id));
            }
            Command::PickPicture => {
                if let Some(id) = self.doc.scene.selected {
                    self.open_dialog(ctx, frame, DialogPurpose::Picture(id));
                }
            }
        }
    }

    /// Does `i`, first asking to save if there are unsaved changes.
    fn intend(&mut self, ctx: &egui::Context, frame: &eframe::Frame, i: Intent) {
        if self.is_dirty() {
            self.file.confirm = Some(i);
        } else {
            self.perform(ctx, frame, i);
        }
    }

    fn perform(&mut self, ctx: &egui::Context, frame: &eframe::Frame, i: Intent) {
        match i {
            Intent::New => self.new_document(),
            Intent::Open(None) => self.open_dialog(ctx, frame, DialogPurpose::Open),
            Intent::Open(Some(p)) => self.open_in_background(ctx, &p),
            Intent::Revert => {
                if let Some(p) = self.file.path.clone() {
                    self.open_in_background(ctx, &p);
                }
            }
            Intent::Quit => {
                self.file.allow_close = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    fn save(&mut self, ctx: &egui::Context, frame: &eframe::Frame, then: Option<Intent>) {
        match self.file.path.clone() {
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
            .file
            .path
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .or_else(|| {
                self.file
                    .recent
                    .first()
                    .and_then(|p| p.parent())
                    .map(Path::to_path_buf)
            });
        let dir = match purpose {
            DialogPurpose::ExportImage => self
                .export
                .dir
                .clone()
                .or_else(|| self.settings.export_dir.clone())
                .or(dir),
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
            DialogPurpose::Open => Box::pin(
                d.add_filter(
                    "vybe3d project or Bryce scene",
                    &[project::EXTENSION, br3::EXTENSION],
                )
                .add_filter("vybe3d project", &[project::EXTENSION])
                .add_filter("Bryce scene", &[br3::EXTENSION])
                .set_title("Open")
                .pick_file(),
            ),
            DialogPurpose::SaveAs(_) => {
                let name = self.file.save_name();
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
                let stem = match &self.file.path {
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
            DialogPurpose::Picture(_) | DialogPurpose::Heights(_) => Box::pin(
                d.set_title("Choose a picture")
                    .add_filter("Images", &PICTURE_EXTENSIONS)
                    .pick_file(),
            ),
        };
        let result = Task::run(ctx, move || {
            pollster::block_on(task).map(|h| h.path().to_path_buf())
        });
        self.file.dialog = Some(Dialog { purpose, result });
    }

    fn poll_dialog(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(d) = &mut self.file.dialog else {
            return;
        };
        let path = match d.result.poll() {
            Status::Sent(p) => p,
            Status::Running => return,
            Status::Ended => {
                self.file.error = Some("The file dialog couldn't be shown.".into());
                None
            }
        };
        let purpose = self.file.dialog.take().expect("checked above").purpose;
        let Some(path) = path else {
            return; // Cancelled.
        };
        match purpose {
            DialogPurpose::Open => self.open_in_background(ctx, &path),
            DialogPurpose::SaveAs(then) => self.begin_save(ctx, with_extension(path), then),
            DialogPurpose::Import => self.add_file_in_background(ctx, &path),
            DialogPurpose::ExportImage => self.export_image_to(ctx, frame, path),
            DialogPurpose::Picture(id) => self.put_picture(ctx, id, &path),
            DialogPurpose::Heights(id) => self.load_heights(ctx, id, &path),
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
        self.file.pending_save = Some(PendingSave {
            path,
            then,
            shot: rx,
            frames: 0,
        });
    }

    fn poll_save(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(p) = &mut self.file.pending_save else {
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
        let p = self.file.pending_save.take().expect("checked above");
        let thumb = shot.and_then(|img| {
            crop_thumbnail(&img, self.ui_state.viewport_rect, ctx.pixels_per_point())
        });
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
        let doc = project::Project {
            scene: &self.doc.scene,
            camera: Some(self.doc.camera.to_doc()),
            thumbnail: thumb.as_ref(),
        };
        match project::save(&path, &doc) {
            Ok(()) => {
                self.file.path = Some(path.clone());
                self.file.remember(&path);
                self.mark_saved();
                self.ui_state.status = format!("Saved {}", self.file.display_name());
                if let Some(i) = then {
                    self.perform(ctx, frame, i);
                }
            }
            Err(e) => {
                self.file.error = Some(format!("Couldn't save \"{}\":\n{e:#}", path.display()));
            }
        }
    }

    // ------------------------------------------------------------ open / new

    /// Closes the window without asking about unsaved changes.
    pub(crate) fn quit_now(&mut self, ctx: &egui::Context) {
        self.file.allow_close = true;
        ctx.send_viewport_cmd(egui::ViewportCommand::Close);
    }

    pub(crate) fn new_document(&mut self) {
        self.doc.scene = Scene::default();
        self.doc.camera = Camera::default();
        if !self.library.skies.is_empty() {
            self.select_sky(0, 0);
        }
        // After the sky: starting a document isn't an undoable step.
        self.doc.history.reset(&self.doc.scene);
        self.ui_state.sky_selected = false;
        self.file.path = None;
        self.file.opened_from = None;
        self.mark_saved();
        self.ui_state.status = "New document".into();
    }

    /// Opens a project or a Bryce scene, here and now (start-up).
    pub(crate) fn open(&mut self, path: &Path) {
        if br3::is_scene(path) {
            let read = br3::read_file(path);
            self.finish_open_scene(path, read);
        } else {
            let read = project::load(path, &mut self.library.cache);
            self.finish_open_project(path, read);
        }
    }

    /// [`App::open`], reading in the background.
    pub(crate) fn open_in_background(&mut self, ctx: &egui::Context, path: &Path) {
        let path = path.to_path_buf();
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let label = format!("Opening {name}");
        if br3::is_scene(&path) {
            self.start_job(ctx, label, move || {
                let read = br3::read_file(&path);
                Box::new(move |app: &mut App| app.finish_open_scene(&path, read))
            });
        } else {
            // The worker fills a copy of the cache, which then takes its place.
            let mut cache = self.library.cache.clone();
            self.start_job(ctx, label, move || {
                let read = project::load(&path, &mut cache);
                Box::new(move |app: &mut App| {
                    app.library.cache = cache;
                    app.finish_open_project(&path, read);
                })
            });
        }
    }

    fn open_failed(&mut self, path: &Path, why: String) {
        self.file.recent.retain(|p| p != path);
        self.file.error = Some(format!("Couldn't open \"{}\":\n{why}", path.display()));
    }

    fn finish_open_project(
        &mut self,
        path: &Path,
        read: vybe_core::error::Result<project::Loaded>,
    ) {
        let loaded = match read {
            Ok(l) => l,
            Err(e) => return self.open_failed(path, e.chain()),
        };
        self.doc.scene = loaded.scene;
        library::restore_pictures(&mut self.doc.scene, &self.library.materials);
        library::restore_clouds(&mut self.doc.scene, &self.library.skies);
        self.doc.history.reset(&self.doc.scene);
        self.doc.camera = loaded
            .camera
            .as_ref()
            .map(Camera::from_doc)
            .unwrap_or_default();
        self.ui_state.sky_selected = false;
        self.file.path = Some(path.to_path_buf());
        self.file.opened_from = None;
        self.file.remember(path);
        self.mark_saved();
        self.file.missing = loaded.missing;
        self.ui_state.status = format!("Opened {}", self.file.display_name());
    }

    /// Puts the image in `path` on the object `id`, reading it in the background.
    pub(crate) fn put_picture(&mut self, ctx: &egui::Context, id: ObjectId, path: &Path) {
        let path = path.to_path_buf();
        self.start_job(ctx, "Reading the picture", move || {
            let read = load_picture(&path);
            Box::new(move |app: &mut App| {
                let picture = match read {
                    Ok(p) => p,
                    Err(e) => {
                        app.file.error = Some(e.chain());
                        return;
                    }
                };
                let Some(o) = app.doc.scene.get_mut(id).filter(|o| !o.locked) else {
                    return;
                };
                app.ui_state.status = format!("{} now shows {}", o.name, picture.texture.name);
                o.material.set_picture(picture);
            })
        });
    }

    /// Takes a Bryce scene as a new, unsaved document (saving makes a project of it).
    fn finish_open_scene(&mut self, path: &Path, read: vybe_core::error::Result<br3::Opened>) {
        let mut opened = match read {
            Ok(o) => o,
            Err(e) => return self.open_failed(path, e.chain()),
        };
        opened.link(&self.library.cache.source_for(path));
        self.doc.scene = opened.scene;
        self.doc.history.reset(&self.doc.scene);
        self.doc.camera = opened.camera.unwrap_or_default();
        self.ui_state.sky_selected = false;
        self.file.path = None;
        self.file.opened_from = Some(path.to_path_buf());
        self.file.remember(path);
        self.mark_saved();
        self.file.missing.clear();
        self.ui_state.status = format!(
            "Opened {}{}",
            self.file.display_name(),
            skipped_note(&opened.skipped)
        );
    }

    // ------------------------------------------------------------ per frame

    /// Polls dialogs and saves, guards window closing, and keeps the title current.
    pub(crate) fn document_frame(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        self.process_file_command(ctx, frame);
        self.poll_dialog(ctx, frame);
        self.poll_save(ctx, frame);

        if ctx.input(|i| i.viewport().close_requested())
            && !self.file.allow_close
            && self.is_dirty()
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            if !self.file.busy() {
                self.file.confirm = Some(Intent::Quit);
            }
        }

        let title = format!(
            "{}{} — vybe3d",
            self.file.display_name(),
            if self.is_dirty() { "*" } else { "" }
        );
        if title != self.file.title {
            ctx.send_viewport_cmd(egui::ViewportCommand::Title(title.clone()));
            self.file.title = title;
        }

        self.document_modals(ctx, frame);
    }

    fn document_modals(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if let Some(intent) = self.file.confirm.clone() {
            let name = self.file.display_name();
            let mut choice = None;
            let modal = egui::Modal::new(egui::Id::unique("save-changes")).show(ctx, |ui| {
                ui.set_width(theme::DIALOG_WIDTH);
                ui.heading("Save changes?");
                ui.add_space(theme::SPACE_M);
                ui.label(format!(
                    "Do you want to save the changes you made to \"{name}\"?"
                ));
                ui.weak("Your changes will be lost if you don't save them.");
                ui.add_space(theme::SPACE_L);
                ui.horizontal(|ui| {
                    if ui.button("Don't Save").clicked() {
                        choice = Some(1);
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let save = ui.add(
                            egui::Button::new(egui::RichText::new("Save").strong())
                                .fill(theme::ACCENT),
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
                    self.file.confirm = None;
                    self.save(ctx, frame, Some(intent));
                }
                Some(1) => {
                    self.file.confirm = None;
                    self.mark_saved(); // Discarded: nothing left to ask about.
                    self.perform(ctx, frame, intent);
                }
                Some(_) => self.file.confirm = None,
                None => {}
            }
        }

        if let Some(msg) = self.file.error.clone() {
            let modal = egui::Modal::new(egui::Id::unique("doc-error")).show(ctx, |ui| {
                ui.set_width(theme::DIALOG_WIDTH);
                ui.heading("Something went wrong");
                ui.add_space(theme::SPACE_M);
                ui.label(msg);
                ui.add_space(theme::SPACE_L);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.button("OK").clicked()
                })
                .inner
            });
            if modal.inner || modal.should_close() {
                self.file.error = None;
            }
        }

        if !self.file.missing.is_empty() {
            let missing = self.file.missing.clone();
            let modal = egui::Modal::new(egui::Id::unique("missing-assets")).show(ctx, |ui| {
                ui.set_width(theme::DIALOG_WIDTH_WIDE);
                ui.heading("Missing library assets");
                ui.add_space(theme::SPACE_M);
                ui.label(
                    "These Bryce library files weren't found, so boxes stand in for them. \
                     Saving keeps the links, so they reappear once the library is available \
                     (run `make extract`, or point vybe3d at it with --data).",
                );
                ui.add_space(theme::SPACE_M);
                egui::ScrollArea::vertical()
                    .max_height(theme::DIALOG_LIST_HEIGHT)
                    .show(ui, |ui| {
                        for m in &missing {
                            ui.monospace(m);
                        }
                    });
                ui.add_space(theme::SPACE_L);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    ui.button("OK").clicked()
                })
                .inner
            });
            if modal.inner || modal.should_close() {
                self.file.missing.clear();
            }
        }
    }

    // ------------------------------------------------------------ menu

    pub(crate) fn file_menu(&mut self, ui: &mut egui::Ui) {
        let busy = self.file.busy();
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
            ui.menu_button("Open Example", |ui| self.example_menu(ui));
        });
        ui.separator();
        if item(ui, "Save", "Ctrl+S", !busy) {
            self.command(Command::Save);
        }
        if item(ui, "Save As…", "Ctrl+Shift+S", !busy) {
            self.command(Command::SaveAs);
        }
        let can_revert = !busy && self.file.path.is_some() && self.is_dirty();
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

    /// The CD's scenes, a submenu to each heading.
    fn example_menu(&mut self, ui: &mut egui::Ui) {
        if self.library.examples.is_empty() {
            ui.add_enabled(false, egui::Button::new("Import your CD to see its scenes"));
            return;
        }
        let mut open = None;
        for group in &self.library.examples {
            ui.menu_button(&group.title, |ui| {
                for (name, path) in &group.scenes {
                    if ui.button(name).clicked() {
                        open = Some(path.clone());
                        ui.close();
                    }
                }
            });
        }
        if let Some(path) = open {
            self.command(Command::Intent(Intent::Open(Some(path))));
        }
    }

    fn recent_menu(&mut self, ui: &mut egui::Ui) {
        let recent: Vec<PathBuf> = self
            .file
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
                .file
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
                    let size = theme::RECENT_THUMB;
                    match &thumb {
                        Some(t) => {
                            ui.add(
                                egui::Image::new(t)
                                    .fit_to_exact_size(size)
                                    .corner_radius(theme::RADIUS_SMALL),
                            );
                        }
                        None => {
                            let (r, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                            ui.painter().rect_filled(
                                r,
                                theme::RADIUS_SMALL,
                                theme::colors(ui.visuals()).thumb_placeholder,
                            );
                        }
                    }
                    ui.add(
                        egui::Button::new(name)
                            .frame(false)
                            .min_size(egui::vec2(theme::RECENT_NAME_WIDTH, theme::RECENT_THUMB.y)),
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
            self.file.recent.clear();
            self.file.recent_thumbs.clear();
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
    fn skipped_objects_are_counted_by_kind() {
        let s = |w: &'static str| ("x".to_string(), w);
        assert_eq!(skipped_note(&[]), "");
        assert_eq!(
            skipped_note(&[
                s("terrains in scenes aren't read yet"),
                s("terrains in scenes aren't read yet"),
                s("lights aren't supported yet"),
                s("meshes in scenes aren't read yet"),
                s("meshes in scenes aren't read yet"),
            ]),
            "; not shown yet: 2 terrains, 1 light, 2 meshes"
        );
    }

    #[test]
    fn documents_opened_from_bryce_scenes_are_named_after_them() {
        let mut f = FileState::default();
        assert_eq!(
            (f.display_name(), f.save_name()),
            ("Untitled".into(), "Untitled.vybe".into())
        );
        f.opened_from = Some("scenes/Lava lake.br3".into());
        assert_eq!(f.display_name(), "Lava lake.br3");
        assert_eq!(f.save_name(), "Lava lake.vybe");
        f.path = Some("p/Mine.vybe".into());
        assert_eq!(
            (f.display_name(), f.save_name()),
            ("Mine.vybe".into(), "Mine.vybe".into())
        );
    }

    #[test]
    fn extension_and_paths() {
        assert_eq!(with_extension("a/b".into()), PathBuf::from("a/b.vybe"));
        assert_eq!(with_extension("a/b.VYBE".into()), PathBuf::from("a/b.VYBE"));
        assert_eq!(
            with_extension("a/b.v2".into()),
            PathBuf::from("a/b.v2.vybe")
        );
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
        let mut d = FileState::default();
        d.remember(Path::new("/nonexistent/a.vybe"));
        d.remember(Path::new("/nonexistent/b.vybe"));
        d.remember(Path::new("/nonexistent/a.vybe"));
        assert_eq!(
            FileState::load_recent(&d.recent_text()),
            [
                PathBuf::from("/nonexistent/a.vybe"),
                PathBuf::from("/nonexistent/b.vybe")
            ]
        );
    }
}
