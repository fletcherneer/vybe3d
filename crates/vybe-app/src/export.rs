//! File → Export Image…: renders the current camera view at a chosen size and saves it as a PNG.
//!
//! Two renderers: the real-time preview (the image looks like the viewport, without the
//! selection highlight) or the ray tracer (`vybe-render`, Bryce's shading; slower).

use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use eframe::egui;
use vybe_core::camera::Camera;
use vybe_render::{Progress, Tile};

use crate::app::App;
use crate::document::Command;
use crate::renderer;
use crate::task::{Sink, Status, Task};
use crate::ui::theme;
use crate::viewport::View;

/// Size presets: name, width, height. Zero means "the viewport's own size".
pub(crate) const PRESETS: [(&str, u32, u32); 7] = [
    ("Viewport size", 0, 0),
    ("HD (1280 × 720)", 1280, 720),
    ("Full HD (1920 × 1080)", 1920, 1080),
    ("QHD (2560 × 1440)", 2560, 1440),
    ("4K UHD (3840 × 2160)", 3840, 2160),
    ("8K UHD (7680 × 4320)", 7680, 4320),
    ("Square (2048 × 2048)", 2048, 2048),
];
const CUSTOM: usize = PRESETS.len();
/// The smallest picture side we'll render, in pixels.
const MIN_SIDE: u32 = 16;
/// The largest side to offer when the GPU can't be asked (every wgpu device manages this).
const FALLBACK_MAX_SIDE: u32 = 4096;

/// Export settings, remembered for the session.
pub struct Export {
    /// The Export Image dialog is showing.
    pub open: bool,
    preset: usize,
    width: u32,
    height: u32,
    grid: bool,
    shadows: bool,
    /// Ray trace instead of using the preview renderer.
    ray_traced: bool,
    /// Folder of the last export.
    pub dir: Option<PathBuf>,
    /// An image being rendered or written in the background.
    writing: Option<Job>,
    /// The one that just finished, still shown until it's closed.
    finished: Option<Job>,
}

/// A small copy of the picture being exported, filled in as it's rendered.
struct Preview {
    /// The exported image's size.
    full: [u32; 2],
    size: [u32; 2],
    rgb: Vec<u8>,
    texture: Option<egui::TextureHandle>,
    /// Changed since the texture was last brought up to date.
    stale: bool,
}

/// The largest picture of `full`'s shape that fits in `room`, never larger than `full`.
fn preview_size([w, h]: [u32; 2], [room_w, room_h]: [u32; 2]) -> [u32; 2] {
    let (w, h) = (w.max(1), h.max(1));
    let scale = (f64::from(room_w) / f64::from(w))
        .min(f64::from(room_h) / f64::from(h))
        .min(1.0);
    [w, h].map(|side| ((f64::from(side) * scale).round() as u32).max(1))
}

impl Preview {
    fn new(full: [u32; 2]) -> Self {
        let size = preview_size(full, theme::EXPORT_PREVIEW);
        let empty = theme::EXPORT_PREVIEW_EMPTY;
        let pixels = size[0] as usize * size[1] as usize;
        Self {
            full,
            size,
            rgb: [empty.r(), empty.g(), empty.b()].repeat(pixels),
            texture: None,
            stale: true,
        }
    }

    /// Takes in the part of the picture at `tile`, `channels` bytes to a pixel, RGB first.
    fn put(&mut self, tile: Tile, pixels: &[u8], channels: usize) {
        // The preview pixels along one side whose middles fall in `from..from + len`.
        let span = |from: u32, len: u32, small: u32, full: u32| {
            let (small64, full) = (u64::from(small), u64::from(full.max(1)));
            let first = (u64::from(from) * small64 / full) as u32;
            let last = (u64::from(from + len) * small64 / full) as u32 + 1;
            (first..last.min(small)).filter_map(move |p| {
                let at = ((2 * u64::from(p) + 1) * full / (2 * small64)) as u32;
                (from..from + len).contains(&at).then_some((p, at - from))
            })
        };
        let [w, h] = self.size;
        for (py, y) in span(tile.y, tile.height, h, self.full[1]) {
            for (px, x) in span(tile.x, tile.width, w, self.full[0]) {
                let from = (y as usize * tile.width as usize + x as usize) * channels;
                let to = (py as usize * w as usize + px as usize) * 3;
                if let Some(rgb) = pixels.get(from..from + 3) {
                    self.rgb[to..to + 3].copy_from_slice(rgb);
                    self.stale = true;
                }
            }
        }
    }

    fn texture(&mut self, ctx: &egui::Context) -> &egui::TextureHandle {
        let size = self.size.map(|side| side as usize);
        let image = || egui::ColorImage::from_rgb(size, &self.rgb);
        let texture = self.texture.get_or_insert_with(|| {
            self.stale = false;
            ctx.load_texture("export-preview", image(), egui::TextureOptions::LINEAR)
        });
        if std::mem::take(&mut self.stale) {
            texture.set(image(), egui::TextureOptions::LINEAR);
        }
        texture
    }
}

/// An export under way.
struct Job {
    task: Task<Step>,
    name: String,
    /// Pixels ray traced so far.
    done: u64,
    saving: bool,
    /// The scene to ray trace is still being made ready.
    preparing: bool,
    started: Instant,
    /// How long it took, once the file is written.
    took: Option<Duration>,
    preview: Preview,
}

impl Job {
    fn new(name: String, size: [u32; 2], task: Task<Step>) -> Self {
        Self {
            task,
            name,
            done: 0,
            saving: false,
            preparing: false,
            started: Instant::now(),
            took: None,
            preview: Preview::new(size),
        }
    }

    /// Marks the file as written.
    fn finish(&mut self) {
        (self.saving, self.took) = (false, Some(self.started.elapsed()));
    }

    fn title(&self) -> &'static str {
        match (self.took, self.saving) {
            (Some(_), _) => "Export complete",
            (None, true) => "Saving image",
            (None, false) if self.preparing => "Preparing scene",
            (None, false) => "Exporting image",
        }
    }

    /// How much is rendered, 0..1.
    fn rendered(&self) -> f32 {
        let [w, h] = self.preview.full;
        let all = (u64::from(w) * u64::from(h)).max(1);
        if self.saving || self.took.is_some() {
            1.0
        } else {
            (self.done as f64 / all as f64).min(1.0) as f32
        }
    }

    /// Takes in the worker's news; the outcome, once there is one.
    fn poll(&mut self) -> Option<Result<String, String>> {
        loop {
            match self.task.poll() {
                Status::Running => return None,
                Status::Sent(Step::Prepared) => self.preparing = false,
                Status::Sent(Step::Tile(tile, rgb)) => {
                    self.done += u64::from(tile.width) * u64::from(tile.height);
                    self.preview.put(tile, &rgb, 3);
                }
                Status::Sent(Step::Saving) => self.saving = true,
                Status::Sent(Step::Done(result)) => return Some(result),
                Status::Ended => {
                    return Some(Err("Exporting the image failed unexpectedly.".into()));
                }
            }
        }
    }
}

/// What an export's worker reports.
enum Step {
    /// The scene is ready: ray tracing begins.
    Prepared,
    /// A ray traced part of the picture, RGB.
    Tile(Tile, Vec<u8>),
    Saving,
    Done(Result<String, String>),
}

/// How often the progress dialog's clock is redrawn.
const CLOCK_TICK: Duration = Duration::from_millis(500);

/// "5 s", or "2 min 05 s".
fn clock(elapsed: Duration) -> String {
    let s = elapsed.as_secs();
    if s < 60 {
        format!("{s} s")
    } else {
        format!("{} min {:02} s", s / 60, s % 60)
    }
}

/// Ray traces `size` pixels and saves them, reporting as it goes. Stops early, writing
/// nothing, once nobody is listening.
fn ray_trace_to(
    sink: &Sink<Step>,
    scene: &vybe_render::RenderScene,
    camera: &Camera,
    (w, h): (u32, u32),
    path: &Path,
) {
    let settings = vybe_render::Settings::default();
    let image = Mutex::new(vybe_render::Image::new(w, h));
    vybe_render::render_tiles(scene, camera, (w, h), &settings, |news| {
        if let Progress::Done(tile, rgb) = news {
            image
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .put_tile(tile, &rgb);
            sink.send(Step::Tile(tile, rgb));
        }
        sink.alive()
    });
    if !sink.alive() {
        return;
    }
    let image = image.into_inner().unwrap_or_else(|e| e.into_inner());
    if sink.send(Step::Saving) {
        let image = crate::render::to_rgba(&image);
        sink.send(Step::Done(save(path, &image)));
    }
}

impl Default for Export {
    fn default() -> Self {
        Self {
            open: false,
            preset: 2,
            width: 1920,
            height: 1080,
            grid: false,
            shadows: true,
            ray_traced: false,
            dir: None,
            writing: None,
            finished: None,
        }
    }
}

/// `--export <file.png> [--size WxH] [--render]`: render the opened scene to an image (ray
/// traced with `--render`), then quit.
pub struct AutoExport {
    path: PathBuf,
    frames: u32,
    started: bool,
}

impl AutoExport {
    pub fn from_args() -> Option<Self> {
        let path = crate::library::option("--export")?;
        Some(Self {
            path: PathBuf::from(path),
            frames: 0,
            started: false,
        })
    }
}

/// Parses `1920x1080` (or `1920×1080`).
pub fn parse_size(s: &str) -> Option<[u32; 2]> {
    let (w, h) = s.split_once(['x', 'X', '×'])?;
    let (w, h) = (w.trim().parse().ok()?, h.trim().parse().ok()?);
    (w >= MIN_SIDE && h >= MIN_SIDE).then_some([w, h])
}

impl Export {
    /// The size preset the dialog starts on.
    pub fn set_default_size(&mut self, preset: usize) {
        self.preset = preset.min(CUSTOM);
    }

    /// An export is running: nothing may change until it's done or cancelled.
    pub fn busy(&self) -> bool {
        self.writing.is_some()
    }
}

/// What the export dialog shows of `job`, running or finished. True once its button
/// (Cancel, then Close) is clicked.
fn progress_dialog(ui: &mut egui::Ui, job: &mut Job) -> bool {
    ui.set_width(theme::EXPORT_WIDTH);
    let room = egui::vec2(
        theme::EXPORT_PREVIEW[0] as f32,
        theme::EXPORT_PREVIEW[1] as f32,
    );
    ui.horizontal_top(|ui| {
        // The picture so far on the left, in a frame that doesn't depend on its shape.
        let (frame, _) = ui.allocate_exact_size(room, egui::Sense::hover());
        let [pw, ph] = job.preview.size.map(|side| side as f32);
        let scale = (room.x / pw).min(room.y / ph);
        let shown = egui::Rect::from_center_size(frame.center(), egui::vec2(pw, ph) * scale);
        let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
        let texture = job.preview.texture(ui.ctx()).id();
        ui.painter()
            .rect_filled(frame, theme::SPACE_S, theme::EXPORT_PREVIEW_EMPTY);
        ui.painter()
            .image(texture, shown, whole, egui::Color32::WHITE);
        ui.add_space(theme::SPACE_L);

        let side = egui::vec2(ui.available_width(), room.y);
        let down = egui::Layout::top_down(egui::Align::Min);
        ui.allocate_ui_with_layout(side, down, |ui| {
            ui.set_min_size(side);
            progress_details(ui, job)
        })
        .inner
    })
    .inner
}

/// The column beside the picture: what's being written at the top, how far it is and the
/// button at the bottom.
fn progress_details(ui: &mut egui::Ui, job: &Job) -> bool {
    ui.heading(job.title());
    ui.add_space(theme::SPACE_S);
    ui.label(&job.name);
    let [w, h] = job.preview.full;
    ui.weak(format!("{w} × {h}"));

    // Stacked from the bottom up: button, then the figures. The picture itself shows the
    // progress.
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
        let row = egui::vec2(ui.available_width(), theme::EXPORT_BUTTON.y);
        let right = egui::Layout::right_to_left(egui::Align::Center);
        let clicked = ui
            .allocate_ui_with_layout(row, right, |ui| {
                // A file being written is seen through.
                let label = match job.took {
                    Some(_) => "Close",
                    None => "Cancel",
                };
                let button = egui::Button::new(label).min_size(theme::EXPORT_BUTTON);
                ui.add_enabled(!job.saving, button).clicked()
            })
            .inner;
        ui.add_space(theme::SPACE_L);
        let done = job.rendered();
        ui.weak(match job.took {
            Some(took) => format!("Took {}", clock(took)),
            None => format!("{} elapsed", clock(job.started.elapsed())),
        });
        let percent = format!("{:.0}%", done * 100.0);
        ui.label(egui::RichText::new(percent).size(theme::FONT_EXPORT_PERCENT));
        clicked
    })
    .inner
}

impl App {
    /// The dialog over everything while an image is exported, which stays to say it's done.
    fn export_progress(&mut self, ctx: &egui::Context) {
        let running = self.export.writing.is_some();
        let Some(job) = self
            .export
            .writing
            .as_mut()
            .or(self.export.finished.as_mut())
        else {
            return;
        };
        if running {
            ctx.request_repaint_after(CLOCK_TICK);
        }
        let mut clicked = false;
        let frame = egui::Frame::popup(&ctx.global_style()).inner_margin(theme::EXPORT_MARGIN);
        let modal = egui::Modal::new(egui::Id::unique("export-progress")).frame(frame);
        let modal = modal.show(ctx, |ui| {
            clicked = progress_dialog(ui, job);
        });
        if !running {
            let enter = ctx.input(|i| i.key_pressed(egui::Key::Enter));
            if clicked || enter || modal.should_close() {
                self.export.finished = None;
            }
        } else if clicked {
            // Dropping the task stops the render.
            self.export.writing = None;
            self.ui_state.status = "Export cancelled".into();
        }
    }

    /// Drives `--export`: waits for the window's first frames, renders, writes, quits.
    pub(crate) fn auto_export_frame(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(a) = &mut self.auto_export else {
            return;
        };
        ctx.request_repaint();
        a.frames += 1;
        if a.frames < 3 {
            return; // Let the viewport settle so "viewport size" is known.
        }
        if !a.started {
            a.started = true;
            let path = a.path.clone();
            if let Some(size) = crate::library::option("--size") {
                match parse_size(&size) {
                    Some([w, h]) => {
                        self.export.preset = CUSTOM;
                        self.export.width = w;
                        self.export.height = h;
                    }
                    None => {
                        eprintln!("error: --size wants WIDTHxHEIGHT, e.g. 1920x1080");
                        self.auto_export = None;
                        self.quit_now(ctx);
                        return;
                    }
                }
            }
            if std::env::args().any(|a| a == "--render") {
                self.export.ray_traced = true;
            }
            self.export_image_to(ctx, frame, path);
        }
        if self.export.writing.is_none() {
            match self.file.error.take() {
                Some(e) => eprintln!("error: {e}"),
                None => println!("{}", self.ui_state.status),
            }
            self.auto_export = None;
            self.quit_now(ctx);
        }
    }

    /// The viewport's size in pixels.
    pub(crate) fn viewport_pixels(&self, ctx: &egui::Context) -> [u32; 2] {
        let ppp = ctx.pixels_per_point();
        let r = self.ui_state.viewport_rect;
        [
            (r.width() * ppp).round().max(1.0) as u32,
            (r.height() * ppp).round().max(1.0) as u32,
        ]
    }

    fn export_size(&self, ctx: &egui::Context) -> [u32; 2] {
        match PRESETS.get(self.export.preset) {
            Some((_, 0, 0)) => self.viewport_pixels(ctx),
            Some((_, w, h)) => [*w, *h],
            None => [self.export.width, self.export.height],
        }
    }

    pub(crate) fn open_export(&mut self) {
        if !self.gpu_ok {
            self.file.error = Some("Image export needs the graphics card renderer.".into());
            return;
        }
        self.export.open = true;
    }

    /// The Export Image dialog, plus finishing background writes.
    pub(crate) fn export_frame(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        if let Some(outcome) = self.export.writing.as_mut().and_then(Job::poll) {
            let job = self.export.writing.take();
            match outcome {
                Ok(message) => {
                    self.ui_state.status = message;
                    self.export.finished = job.map(|mut job| {
                        job.finish();
                        job
                    });
                }
                Err(e) => {
                    self.ui_state.status.clear();
                    self.file.error = Some(e);
                }
            }
        }
        self.export_progress(ctx);
        if !self.export.open {
            return;
        }
        let max_side = frame
            .wgpu_render_state()
            .map(renderer::max_image_side)
            .unwrap_or(FALLBACK_MAX_SIDE);
        let viewport = self.viewport_pixels(ctx);
        let mut go = false;
        let mut cancel = false;
        let modal = egui::Modal::new(egui::Id::unique("export-image")).show(ctx, |ui| {
            ui.set_width(theme::DIALOG_WIDTH);
            ui.heading("Export Image");
            ui.add_space(theme::SPACE_M);
            let e = &mut self.export;
            egui::Grid::new("export-grid")
                .num_columns(2)
                .spacing([12.0, 8.0])
                .show(ui, |ui| {
                    ui.label("Size");
                    let name = |i: usize| match PRESETS.get(i) {
                        Some((n, 0, 0)) => format!("{n} ({} × {})", viewport[0], viewport[1]),
                        Some((n, _, _)) => (*n).to_string(),
                        None => "Custom".to_string(),
                    };
                    egui::ComboBox::from_id_salt("export-size")
                        .width(230.0)
                        .selected_text(name(e.preset))
                        .show_ui(ui, |ui| {
                            for i in 0..=CUSTOM {
                                ui.selectable_value(&mut e.preset, i, name(i));
                            }
                        });
                    ui.end_row();

                    // Width × height: shows the preset's size; editing it switches to Custom.
                    let [mut w, mut h] = match PRESETS.get(e.preset) {
                        Some((_, 0, 0)) => viewport,
                        Some((_, w, h)) => [*w, *h],
                        None => [e.width, e.height],
                    };
                    ui.label("Pixels");
                    ui.horizontal(|ui| {
                        let a = ui.add(
                            egui::DragValue::new(&mut w)
                                .range(MIN_SIDE..=max_side)
                                .speed(4),
                        );
                        ui.label("×");
                        let b = ui.add(
                            egui::DragValue::new(&mut h)
                                .range(MIN_SIDE..=max_side)
                                .speed(4),
                        );
                        if a.changed() || b.changed() {
                            e.preset = CUSTOM;
                            e.width = w;
                            e.height = h;
                        }
                    });
                    ui.end_row();

                    ui.label("Quality");
                    ui.horizontal(|ui| {
                        ui.radio_value(&mut e.ray_traced, false, "Preview");
                        ui.radio_value(&mut e.ray_traced, true, "Ray traced");
                    });
                    ui.end_row();

                    if !e.ray_traced {
                        ui.label("Show");
                        ui.horizontal(|ui| {
                            ui.checkbox(&mut e.shadows, "Shadows");
                            ui.checkbox(&mut e.grid, "Ground grid");
                        });
                        ui.end_row();
                    }
                });
            ui.add_space(theme::SPACE_M);
            let [w, h] = match PRESETS.get(e.preset) {
                Some((_, 0, 0)) => viewport,
                Some((_, w, h)) => [*w, *h],
                None => [e.width, e.height],
            };
            let too_big =
                w.max(h) > max_side || u64::from(w) * u64::from(h) > renderer::MAX_IMAGE_PIXELS;
            if too_big {
                ui.colored_label(
                    ui.visuals().error_fg_color,
                    "That's larger than this graphics card can export.",
                );
            }
            ui.weak(if e.ray_traced {
                "Uses the viewport's camera. Ray traced with Bryce's shading: reflections, \
                 glass and shadows. Takes longer; the sky is still the preview's."
            } else {
                "Uses the viewport's camera. A different shape from the viewport shows more or \
                 less at the sides. Looks like the viewport."
            });
            ui.add_space(theme::SPACE_L);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let export = ui.add_enabled(
                    !too_big,
                    egui::Button::new(egui::RichText::new("Export…").strong()).fill(theme::ACCENT),
                );
                if export.clicked() || (!too_big && ui.input(|i| i.key_pressed(egui::Key::Enter))) {
                    go = true;
                }
                if ui.button("Cancel").clicked() {
                    cancel = true;
                }
            });
        });
        if go {
            self.export.open = false;
            self.command(Command::ExportImage);
        } else if cancel || modal.should_close() {
            self.export.open = false;
        }
    }

    /// Renders the image set up in the dialog and writes it to `path` (in the background).
    pub(crate) fn export_image_to(
        &mut self,
        ctx: &egui::Context,
        frame: &eframe::Frame,
        path: PathBuf,
    ) {
        let path = with_png_extension(path);
        let Some(rs) = frame.wgpu_render_state() else {
            self.file.error = Some("Image export needs the graphics card renderer.".into());
            return;
        };
        let size = self.export_size(ctx);
        self.export.dir = path.parent().map(Path::to_path_buf);
        let name = display_name(&path);
        self.export.finished = None;
        if self.export.ray_traced {
            let build = self.render_scene();
            let camera = self.doc.camera;
            self.ui_state.status = format!("Rendering {name}…");
            let threads = self.settings.render_threads;
            let task = Task::spawn(ctx, move |sink| {
                vybe_render::with_threads(threads, move || {
                    let scene = build();
                    if sink.send(Step::Prepared) {
                        ray_trace_to(&sink, &scene, &camera, (size[0], size[1]), &path);
                    }
                });
            });
            let mut job = Job::new(name, size, task);
            job.preparing = true;
            self.export.writing = Some(job);
            return;
        }
        let view = View {
            grid: self.export.grid,
            shadows: self.export.shadows,
            selection: false,
        };
        // Textures still baking for the viewport are finished first, so the image has them.
        let lib = &mut self.library;
        lib.textures
            .update(ctx, &self.doc.scene, &lib.materials, true);
        let image = match renderer::render_image(rs, &self.frame_sized(size, view)) {
            Ok(img) => img,
            Err(e) => {
                self.file.error = Some(format!("Couldn't render the image: {e}"));
                return;
            }
        };
        self.ui_state.status = format!("Exporting {name}…");
        let mut preview = Preview::new([image.width, image.height]);
        let all = Tile {
            x: 0,
            y: 0,
            width: image.width,
            height: image.height,
        };
        preview.put(all, &image.rgba, 4);
        let size = preview.full;
        let task = Task::run(ctx, move || Step::Done(save(&path, &image)));
        let mut job = Job::new(name, size, task);
        job.preview = preview;
        job.saving = true;
        self.export.writing = Some(job);
    }
}

/// Writes the PNG and says how it went, for the status line or an error dialog.
fn save(path: &Path, image: &renderer::Image) -> Result<String, String> {
    write_png(path, image)
        .map(|()| {
            format!(
                "Exported {} ({} × {})",
                display_name(path),
                image.width,
                image.height
            )
        })
        .map_err(|e| format!("Couldn't save \"{}\":\n{e}", path.display()))
}

fn display_name(path: &Path) -> String {
    path.file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn with_png_extension(mut path: PathBuf) -> PathBuf {
    if !path
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("png"))
    {
        let mut name = path.file_name().unwrap_or_default().to_os_string();
        name.push(".png");
        path.set_file_name(name);
    }
    path
}

/// Writes an RGB PNG next to `path` first, then moves it into place, so a failed export never
/// leaves half a file.
fn write_png(path: &Path, image: &renderer::Image) -> std::io::Result<()> {
    let mut tmp = path.as_os_str().to_os_string();
    tmp.push(".partial");
    let tmp = PathBuf::from(tmp);
    let result = (|| {
        let file = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        let mut enc = png::Encoder::new(file, image.width, image.height);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut w = enc.write_header().map_err(std::io::Error::other)?;
        let rgb: Vec<u8> = image
            .rgba
            .as_chunks::<4>()
            .0
            .iter()
            .flat_map(|p| [p[0], p[1], p[2]])
            .collect();
        w.write_image_data(&rgb).map_err(std::io::Error::other)?;
        w.finish().map_err(std::io::Error::other)?;
        std::fs::rename(&tmp, path)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes() {
        assert_eq!(parse_size("1920x1080"), Some([1920, 1080]));
        assert_eq!(parse_size("640 × 480"), Some([640, 480]));
        assert_eq!(parse_size("8x8"), None);
        assert_eq!(parse_size("wide"), None);
    }

    #[test]
    fn png_extension() {
        assert_eq!(with_png_extension("a/b".into()), PathBuf::from("a/b.png"));
        assert_eq!(
            with_png_extension("a/b.PNG".into()),
            PathBuf::from("a/b.PNG")
        );
        assert_eq!(
            with_png_extension("a/b.jpg".into()),
            PathBuf::from("a/b.jpg.png")
        );
    }

    #[test]
    fn writes_a_readable_png() {
        let dir = std::env::temp_dir().join(format!("vybe-export-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.png");
        let image = renderer::Image {
            width: 3,
            height: 2,
            rgba: (0..6).flat_map(|i| [i * 40, 100, 200, 255]).collect(),
        };
        write_png(&path, &image).unwrap();
        let mut r = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&path).unwrap()))
            .read_info()
            .unwrap();
        let mut buf = vec![0; r.output_buffer_size().unwrap()];
        let info = r.next_frame(&mut buf).unwrap();
        assert_eq!((info.width, info.height), (3, 2));
        assert_eq!(&buf[..6], &[0, 100, 200, 40, 100, 200]);
        assert!(!dir.join("out.png.partial").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    fn run(job: &mut Job) -> Result<String, String> {
        loop {
            if let Some(outcome) = job.poll() {
                return outcome;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn render_job(path: PathBuf, (w, h): (u32, u32)) -> Job {
        let ctx = egui::Context::default();
        let scene = vybe_render::RenderScene::new(
            &vybe_core::scene::Scene::default(),
            &|_, _| None,
            std::sync::Arc::new(vybe_materials::Tables::fallback()),
        );
        let task = Task::spawn(&ctx, move |sink| {
            ray_trace_to(&sink, &scene, &Camera::default(), (w, h), &path);
        });
        Job::new("out.png".into(), [w, h], task)
    }

    #[test]
    fn a_ray_traced_export_reports_its_progress_and_writes_the_file() {
        let dir = std::env::temp_dir().join(format!("vybe-export-job-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.png");
        // Not a whole number of tiles.
        let mut job = render_job(path.clone(), (20, 21));
        assert_eq!(job.rendered(), 0.0);
        job.preparing = true;
        assert_eq!(job.title(), "Preparing scene");
        job.preparing = false;
        assert_eq!(job.title(), "Exporting image");
        let message = run(&mut job).unwrap();
        assert!(message.contains("20 × 21"), "{message}");
        assert_eq!((job.rendered(), job.title()), (1.0, "Saving image"));
        job.finish();
        assert_eq!((job.rendered(), job.title()), (1.0, "Export complete"));
        assert!(job.took.is_some() && !job.saving);
        // Every pixel arrived, in the bar and in the preview.
        assert_eq!((job.done, job.preview.size), (20 * 21, [20, 21]));
        assert!(path.exists());
        // A file that can't be written is reported.
        let mut job = render_job(dir.join("missing").join("out.png"), (16, 16));
        assert!(run(&mut job).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_preview_fits_its_room_without_growing() {
        assert_eq!(preview_size([3840, 2160], [480, 270]), [480, 270]);
        assert_eq!(preview_size([1000, 2000], [480, 270]), [135, 270]);
        assert_eq!(preview_size([64, 32], [480, 270]), [64, 32]);
        assert_eq!(preview_size([100_000, 1], [480, 270]), [480, 1]);
    }

    #[test]
    fn tiles_fill_the_whole_preview_and_only_their_own_part() {
        let full = [1001, 777];
        let mut preview = Preview::new(full);
        let empty = preview.rgb.clone();
        let tiles = vybe_render::tiles((full[0], full[1]));
        let red = |t: &Tile| [200, 0, 0].repeat((t.width * t.height) as usize);
        preview.put(tiles[0], &red(&tiles[0]), 3);
        let painted = preview.rgb.chunks(3).filter(|p| *p == [200, 0, 0]).count();
        assert!(painted > 0 && painted < empty.len() / 30, "{painted}");
        for t in &tiles {
            preview.put(*t, &red(t), 3);
        }
        assert!(preview.rgb.chunks(3).all(|p| p == [200, 0, 0]));
        // Too few bytes are left out, not a crash.
        preview.put(tiles[0], &[1, 2], 3);
    }

    #[test]
    fn elapsed_time_reads_naturally() {
        assert_eq!(clock(Duration::from_millis(5900)), "5 s");
        assert_eq!(clock(Duration::from_secs(125)), "2 min 05 s");
    }
}
