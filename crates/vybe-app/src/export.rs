//! File → Export Image…: renders the current camera view at a chosen size and saves it as a PNG.
//!
//! Two renderers: the real-time preview (the image looks like the viewport, without the
//! selection highlight) or the ray tracer (`vybe-render`, Bryce's shading; slower).

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;
use vybe_core::camera::Camera;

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
    /// What the last export wrote, until the dialog saying so is closed.
    finished: Option<String>,
}

/// An export under way.
struct Job {
    task: Task<Step>,
    name: String,
    /// How much is rendered, 0..1.
    rendered: f32,
    saving: bool,
    started: Instant,
}

impl Job {
    fn new(name: String, task: Task<Step>) -> Self {
        Self {
            task,
            name,
            rendered: 0.0,
            saving: false,
            started: Instant::now(),
        }
    }

    /// Takes in the worker's news; the outcome, once there is one.
    fn poll(&mut self) -> Option<Result<String, String>> {
        loop {
            match self.task.poll() {
                Status::Running => return None,
                Status::Sent(Step::Rendered(done)) => self.rendered = done,
                Status::Sent(Step::Saving) => (self.rendered, self.saving) = (1.0, true),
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
    Rendered(f32),
    Saving,
    Done(Result<String, String>),
}

/// Rows ray traced between progress reports.
const BAND: u32 = 8;
/// How often the progress dialog's clock is redrawn.
const CLOCK_TICK: Duration = Duration::from_millis(500);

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
    let mut image = vybe_render::Image::new(w, h);
    for y in (0..h).step_by(BAND as usize) {
        let end = (y + BAND).min(h);
        if !sink.alive() {
            return;
        }
        let rows = vybe_render::render_rows(scene, camera, (w, h), y..end, &settings);
        image.put_rows(y, &rows);
        sink.send(Step::Rendered(end as f32 / h as f32));
    }
    if sink.send(Step::Saving) {
        let image = crate::render::to_rgba(&image);
        sink.send(Step::Done(save(path, &image)));
    }
}

/// "5 s", or "2 min 05 s".
fn clock(elapsed: Duration) -> String {
    let s = elapsed.as_secs();
    if s < 60 {
        format!("{s} s")
    } else {
        format!("{} min {:02} s", s / 60, s % 60)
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

    /// The running export's name and how far it is (unknown while saving).
    pub fn progress(&self) -> Option<(&'static str, Option<f32>)> {
        self.writing
            .as_ref()
            .map(|j| ("Exporting", (!j.saving).then_some(j.rendered)))
    }
}

impl App {
    /// The dialog over everything while an image is exported, and the one saying it's done.
    fn export_progress(&mut self, ctx: &egui::Context) {
        let mut cancel = false;
        if let Some(job) = &self.export.writing {
            ctx.request_repaint_after(CLOCK_TICK);
            egui::Modal::new(egui::Id::unique("export-progress")).show(ctx, |ui| {
                ui.set_width(theme::DIALOG_WIDTH);
                ui.heading(format!("Exporting {}", job.name));
                ui.add_space(theme::SPACE_M);
                if job.saving {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Saving the file…");
                    });
                } else {
                    ui.add(egui::ProgressBar::new(job.rendered).show_percentage());
                }
                ui.weak(format!("{} elapsed", clock(job.started.elapsed())));
                ui.add_space(theme::SPACE_L);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    // A file being written is seen through.
                    cancel = ui
                        .add_enabled(!job.saving, egui::Button::new("Cancel"))
                        .clicked();
                });
            });
        }
        if cancel {
            // Dropping the task stops the render.
            self.export.writing = None;
            self.ui_state.status = "Export cancelled".into();
        }
        let Some(message) = &self.export.finished else {
            return;
        };
        let mut close = false;
        let modal = egui::Modal::new(egui::Id::unique("export-done")).show(ctx, |ui| {
            ui.set_width(theme::DIALOG_WIDTH);
            ui.heading("Export complete");
            ui.add_space(theme::SPACE_M);
            ui.label(message);
            ui.add_space(theme::SPACE_L);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                close = ui.button("OK").clicked() || ui.input(|i| i.key_pressed(egui::Key::Enter));
            });
        });
        if close || modal.should_close() {
            self.export.finished = None;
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
            self.export.writing = None;
            match outcome {
                Ok(message) => {
                    self.ui_state.status = message.clone();
                    self.export.finished = Some(message);
                }
                Err(e) => self.file.error = Some(e),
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
            let scene = self.render_scene();
            let camera = self.doc.camera;
            self.ui_state.status = format!("Rendering {name}…");
            let threads = self.settings.render_threads;
            let task = Task::spawn(ctx, move |sink| {
                vybe_render::with_threads(threads, move || {
                    ray_trace_to(&sink, &scene, &camera, (size[0], size[1]), &path);
                });
            });
            self.export.writing = Some(Job::new(name, task));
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
        let task = Task::run(ctx, move || Step::Done(save(&path, &image)));
        let mut job = Job::new(name, task);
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
        Job::new("out.png".into(), task)
    }

    #[test]
    fn a_ray_traced_export_reports_its_progress_and_writes_the_file() {
        let dir = std::env::temp_dir().join(format!("vybe-export-job-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("out.png");
        // Not a whole number of bands.
        let mut job = render_job(path.clone(), (20, 21));
        let message = run(&mut job).unwrap();
        assert!(message.contains("20 × 21"), "{message}");
        assert_eq!((job.rendered, job.saving), (1.0, true));
        assert!(path.exists());
        // A file that can't be written is reported.
        let mut job = render_job(dir.join("missing").join("out.png"), (16, 16));
        assert!(run(&mut job).is_err());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn elapsed_time_reads_naturally() {
        assert_eq!(clock(Duration::from_millis(5900)), "5 s");
        assert_eq!(clock(Duration::from_secs(125)), "2 min 05 s");
    }
}
