//! The editor's panels: Library (left), Properties + Layers (right), the menu bar, and the
//! painted icons and theme they share. Layout follows familiar creative-app conventions: the
//! scene is a stack of layers with visibility and lock toggles, drag-to-reorder and per-layer
//! actions, and Properties shows whatever layer is selected.

use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, pos2, vec2};
use glam::Vec3;
use vybe_formats::Rgb;
use vybe_formats::sky::{SkyMode, flag};

use crate::import::AssetKind;
use crate::library::SkyLibrary;
use crate::mesh::Primitive;
use crate::thumbs::Thumb;
use crate::{App, Camera, Tab};

// ---------------------------------------------------------------------- theme

pub(crate) const ACCENT: Color32 = Color32::from_rgb(56, 132, 230);
const HEADER_BG: Color32 = Color32::from_rgb(30, 30, 33);
const ROW_SELECTED: Color32 = Color32::from_rgb(52, 74, 104);
const ROW_HOVER: Color32 = Color32::from_rgb(52, 52, 57);
const ICON: Color32 = Color32::from_gray(200);
const ICON_DIM: Color32 = Color32::from_gray(95);

pub fn style(ctx: &egui::Context) {
    ctx.set_visuals(egui::Visuals::dark());
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = vec2(6.0, 5.0);
        s.spacing.button_padding = vec2(8.0, 3.0);
        let v = &mut s.visuals;
        v.panel_fill = Color32::from_rgb(40, 40, 44);
        v.window_fill = Color32::from_rgb(44, 44, 48);
        v.extreme_bg_color = Color32::from_rgb(26, 26, 29);
        v.faint_bg_color = Color32::from_rgb(46, 46, 50);
        v.selection.bg_fill = ACCENT;
        v.selection.stroke = Stroke::new(1.0, Color32::WHITE);
        v.hyperlink_color = ACCENT;
        let r = egui::CornerRadius::same(3);
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.corner_radius = r;
        }
        v.widgets.inactive.weak_bg_fill = Color32::from_rgb(58, 58, 63);
        v.widgets.inactive.bg_fill = Color32::from_rgb(58, 58, 63);
        v.widgets.hovered.weak_bg_fill = Color32::from_rgb(72, 72, 78);
        v.widgets.active.weak_bg_fill = Color32::from_rgb(82, 82, 90);
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, Color32::from_rgb(28, 28, 31));
    });
}

pub fn panel_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(Color32::from_rgb(40, 40, 44))
        .inner_margin(egui::Margin::ZERO)
}

/// A full-width panel title strip, e.g. "LAYERS".
fn header(ui: &mut egui::Ui, title: &str, right: impl FnOnce(&mut egui::Ui)) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 26.0), Sense::hover());
    ui.painter().rect_filled(rect, 0.0, HEADER_BG);
    ui.painter().text(
        rect.left_center() + vec2(10.0, 0.0),
        egui::Align2::LEFT_CENTER,
        title.to_uppercase(),
        egui::FontId::proportional(11.5),
        Color32::from_gray(175),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(rect.shrink2(vec2(6.0, 2.0)))
            .layout(egui::Layout::right_to_left(egui::Align::Center)),
    );
    right(&mut child);
}

/// Body content with the usual panel padding.
fn padded<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(10, 8))
        .show(ui, add)
        .inner
}

// ---------------------------------------------------------------------- icons

#[derive(Clone, Copy)]
enum Icon {
    Eye(bool),
    Lock(bool),
    Trash,
    Plus,
    Duplicate,
    Up,
    Down,
    Frame,
    Undo,
    Redo,
}

fn paint_icon(p: &egui::Painter, r: Rect, icon: Icon, color: Color32) {
    let c = r.center();
    let s = Stroke::new(1.4, color);
    match icon {
        Icon::Eye(open) => {
            let w = r.width().min(r.height()) * 0.42;
            let lid = |sign: f32| -> Vec<Pos2> {
                (0..=12)
                    .map(|i| {
                        let t = i as f32 / 12.0 * 2.0 - 1.0;
                        pos2(c.x + t * w, c.y + sign * (1.0 - t * t) * w * 0.55)
                    })
                    .collect()
            };
            if open {
                p.add(egui::Shape::line(lid(-1.0), s));
                p.add(egui::Shape::line(lid(1.0), s));
                p.circle_filled(c, w * 0.28, color);
            } else {
                p.add(egui::Shape::line(lid(1.0), s));
                for t in [-0.6f32, 0.0, 0.6] {
                    let x = c.x + t * w;
                    let y = c.y + (1.0 - t * t) * w * 0.55;
                    p.line_segment([pos2(x, y), pos2(x + t * 2.0, y + 3.0)], s);
                }
            }
        }
        Icon::Lock(locked) => {
            let body = Rect::from_center_size(c + vec2(0.0, 2.5), vec2(9.0, 7.0));
            p.rect_filled(body, 1.0, color);
            let top = body.top();
            let (l, rr) = (c.x - 3.0, c.x + 3.0);
            let arc: Vec<Pos2> = (0..=10)
                .map(|i| {
                    let a = std::f32::consts::PI * i as f32 / 10.0;
                    pos2(c.x - a.cos() * 3.0, top - 1.0 - a.sin() * 4.0)
                })
                .collect();
            p.add(egui::Shape::line(arc, s));
            p.line_segment([pos2(rr, top - 1.0), pos2(rr, top)], s);
            if locked {
                p.line_segment([pos2(l, top - 1.0), pos2(l, top)], s);
            }
        }
        Icon::Trash => {
            let body = Rect::from_min_max(c + vec2(-4.0, -3.0), c + vec2(4.0, 6.0));
            p.rect_stroke(body, 1.0, s, egui::StrokeKind::Inside);
            p.line_segment([c + vec2(-6.0, -4.5), c + vec2(6.0, -4.5)], s);
            p.line_segment([c + vec2(-2.0, -6.5), c + vec2(2.0, -6.5)], s);
            for x in [-1.5f32, 1.5] {
                p.line_segment([c + vec2(x, -1.0), c + vec2(x, 4.0)], s);
            }
        }
        Icon::Plus => {
            p.line_segment([c + vec2(-6.0, 0.0), c + vec2(6.0, 0.0)], s);
            p.line_segment([c + vec2(0.0, -6.0), c + vec2(0.0, 6.0)], s);
        }
        Icon::Duplicate => {
            let a = Rect::from_min_size(c + vec2(-6.0, -6.0), vec2(8.0, 8.0));
            p.rect_stroke(a, 1.0, s, egui::StrokeKind::Inside);
            let b = a.translate(vec2(4.0, 4.0));
            p.rect_filled(b, 1.0, HEADER_BG);
            p.rect_stroke(b, 1.0, s, egui::StrokeKind::Inside);
        }
        Icon::Up | Icon::Down => {
            let k = if matches!(icon, Icon::Up) { -1.0 } else { 1.0 };
            p.add(egui::Shape::convex_polygon(
                vec![
                    c + vec2(0.0, 4.0 * k),
                    c + vec2(-5.0, -2.5 * k),
                    c + vec2(5.0, -2.5 * k),
                ],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Undo | Icon::Redo => {
            let k = if matches!(icon, Icon::Undo) {
                1.0
            } else {
                -1.0
            };
            // A hooked arrow: an arc over the top, arrowhead at the start.
            let arc: Vec<Pos2> = (0..=12)
                .map(|i| {
                    let a = std::f32::consts::PI * (0.1 + 0.9 * i as f32 / 12.0);
                    c + vec2(-k * a.cos() * 5.5, -a.sin() * 5.0 + 3.0)
                })
                .collect();
            let tip = arc[0];
            p.add(egui::Shape::line(arc, s));
            p.add(egui::Shape::convex_polygon(
                vec![
                    tip + vec2(-k * 3.5, -1.0),
                    tip + vec2(k * 3.0, -2.5),
                    tip + vec2(k * 1.0, 3.5),
                ],
                color,
                Stroke::NONE,
            ));
        }
        Icon::Frame => {
            for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                let corner = c + vec2(dx * 6.0, dy * 5.0);
                p.line_segment([corner, corner - vec2(dx * 3.5, 0.0)], s);
                p.line_segment([corner, corner - vec2(0.0, dy * 3.5)], s);
            }
        }
    }
}

/// A small square toolbar button showing an icon.
fn icon_button(ui: &mut egui::Ui, icon: Icon, enabled: bool, tip: &str) -> egui::Response {
    let sense = if enabled {
        Sense::click()
    } else {
        Sense::hover()
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(26.0, 22.0), sense);
    if enabled && resp.hovered() {
        ui.painter().rect_filled(rect, 3.0, ROW_HOVER);
    }
    paint_icon(
        ui.painter(),
        rect,
        icon,
        if enabled { ICON } else { ICON_DIM },
    );
    let resp = resp.on_hover_text(tip);
    if enabled {
        resp
    } else {
        resp.with_new_rect(Rect::NOTHING)
    }
}

// ---------------------------------------------------------------------- sky thumbnails

/// Uploads Bryce's preview of every sky preset as a texture.
/// Columns and square cell size for a thumbnail grid `width` wide: cells of about 80 px, 2 to
/// 4 across, 6 px apart.
fn grid_cells(width: f32) -> (usize, f32) {
    let avail = (width - 1.0).max(0.0);
    let cols = ((avail + 6.0) / 80.0).floor().clamp(2.0, 4.0) as usize;
    let cell = ((avail - 6.0 * (cols - 1) as f32) / cols as f32)
        .floor()
        .max(16.0);
    (cols, cell)
}

enum TileImage<'a> {
    Loading,
    Failed,
    Ready(&'a egui::TextureHandle),
}

/// A clickable square picture with a caption underneath, for the Library's grids.
fn thumb_tile(ui: &mut egui::Ui, cell: f32, pic: TileImage, label: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(vec2(cell, cell + 16.0), Sense::click());
    let frame = Rect::from_min_size(rect.min, vec2(cell, cell));
    let painter = ui.painter();
    let bg = if resp.hovered() {
        ROW_HOVER
    } else {
        Color32::from_rgb(32, 32, 36)
    };
    painter.rect_filled(frame, 3.0, bg);
    let placeholder = |text: &str| {
        painter.text(
            frame.center(),
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(16.0),
            ICON_DIM,
        )
    };
    match pic {
        TileImage::Ready(t) => {
            painter.image(
                t.id(),
                frame.shrink(cell * 0.08),
                Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                Color32::WHITE,
            );
        }
        TileImage::Loading => {
            placeholder("…");
        }
        TileImage::Failed => {
            placeholder("?");
        }
    }
    if resp.hovered() {
        painter.rect_stroke(
            frame,
            3.0,
            Stroke::new(1.0, Color32::from_gray(200)),
            egui::StrokeKind::Inside,
        );
    }
    let galley = painter.layout_no_wrap(
        label.to_owned(),
        egui::FontId::proportional(11.0),
        Color32::from_gray(180),
    );
    let text = Rect::from_min_size(pos2(rect.left(), frame.bottom() + 2.0), vec2(cell, 14.0));
    let x = text.left() + ((cell - galley.size().x) / 2.0).max(0.0);
    painter
        .with_clip_rect(text)
        .galley(pos2(x, text.top()), galley, Color32::WHITE);
    resp
}

/// A Library tile's hover popup: the asset drawn large, its name, and what a click does. Until
/// the large picture is ready the small one stands in, scaled up.
fn preview_tooltip(
    ui: &mut egui::Ui,
    thumbs: &mut crate::thumbs::AssetThumbs,
    path: &std::path::Path,
    name: &str,
) {
    let side = crate::thumbs::LARGE as f32 / ui.ctx().pixels_per_point().max(1.0);
    let side = side.max(200.0);
    let (rect, _) = ui.allocate_exact_size(vec2(side, side), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, 3.0, Color32::from_rgb(32, 32, 36));
    let uv = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));
    let large = match thumbs.large(ui.ctx(), path) {
        Thumb::Ready(t) => Some(t.id()),
        _ => None,
    };
    let small = match thumbs.get(path) {
        Thumb::Ready(t) => Some(t.id()),
        _ => None,
    };
    match large.or(small) {
        Some(id) => {
            painter.image(id, rect.shrink(side * 0.04), uv, Color32::WHITE);
        }
        None => {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "…",
                egui::FontId::proportional(24.0),
                ICON_DIM,
            );
        }
    }
    ui.strong(name);
    ui.weak("Click to add as a new layer");
}

/// Shaded pictures of the basic shapes, in [`Primitive::ALL`] order, for the Shapes tab.
pub fn shape_thumbnails(ctx: &egui::Context) -> Vec<egui::TextureHandle> {
    const N: usize = 96;
    Primitive::ALL
        .into_iter()
        .map(|p| {
            let px = crate::mesh::thumbnail(&p.mesh(), N, [0.86, 0.88, 0.92]);
            let rgba: Vec<u8> = px.into_iter().flatten().collect();
            let image = egui::ColorImage::from_rgba_unmultiplied([N, N], &rgba);
            ctx.load_texture(
                format!("shape-{}", p.name()),
                image,
                egui::TextureOptions::LINEAR,
            )
        })
        .collect()
}

pub fn sky_thumbnails(
    ctx: &egui::Context,
    libraries: &[SkyLibrary],
) -> Vec<Vec<Option<egui::TextureHandle>>> {
    libraries
        .iter()
        .enumerate()
        .map(|(li, lib)| {
            lib.presets
                .iter()
                .enumerate()
                .map(|(pi, p)| {
                    let img = p.preview.as_ref()?;
                    let rgb: Vec<u8> = img.rgb.iter().flatten().copied().collect();
                    let image = egui::ColorImage::from_rgb([img.width, img.height], &rgb);
                    Some(ctx.load_texture(
                        format!("sky-{li}-{pi}"),
                        image,
                        egui::TextureOptions::LINEAR,
                    ))
                })
                .collect()
        })
        .collect()
}

fn sky_thumb(
    thumbs: &[Vec<Option<egui::TextureHandle>>],
    (library, index): (usize, usize),
) -> Option<&egui::TextureHandle> {
    thumbs.get(library)?.get(index)?.as_ref()
}

// ---------------------------------------------------------------------- widgets

fn vec3_edit(ui: &mut egui::Ui, v: &mut Vec3, speed: f64, suffix: Option<&str>) {
    ui.horizontal(|ui| {
        for (c, label) in [(&mut v.x, "X"), (&mut v.y, "Y"), (&mut v.z, "Z")] {
            let mut d = egui::DragValue::new(c)
                .speed(speed)
                .prefix(format!("{label} "))
                .max_decimals(2);
            if let Some(s) = suffix {
                d = d.suffix(s);
            }
            ui.add(d);
        }
    });
}

/// A collapsible property group with a two-column label/control grid.
fn section(ui: &mut egui::Ui, title: &str, body: impl FnOnce(&mut egui::Ui)) {
    egui::CollapsingHeader::new(egui::RichText::new(title).strong())
        .default_open(true)
        .show(ui, |ui| {
            egui::Grid::new(title)
                .num_columns(2)
                .spacing([12.0, 6.0])
                .min_col_width(78.0)
                .show(ui, body);
        });
}

fn row(
    ui: &mut egui::Ui,
    label: &str,
    widget: impl FnOnce(&mut egui::Ui) -> egui::Response,
) -> egui::Response {
    ui.label(label);
    let r = widget(ui);
    ui.end_row();
    r
}

fn color(ui: &mut egui::Ui, label: &str, c: &mut Rgb) {
    row(ui, label, |ui| ui.color_edit_button_rgb(&mut c.0));
}

fn slider(ui: &mut egui::Ui, label: &str, v: &mut f64, range: std::ops::RangeInclusive<f64>) {
    row(ui, label, |ui| ui.add(egui::Slider::new(v, range)));
}

fn color32(c: [f32; 3]) -> Color32 {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgb(b(c[0]), b(c[1]), b(c[2]))
}

/// What a click in the Layers panel asks for; applied after the list is drawn.
enum LayerAction {
    Select(usize),
    SelectSky,
    Delete(usize),
    Duplicate(usize),
    Move { from: usize, to: usize },
    Frame(usize),
}

// ---------------------------------------------------------------------- panels

impl App {
    pub(crate) fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.label(egui::RichText::new("vybe3d").strong().color(ACCENT));
            ui.add_space(6.0);
            ui.menu_button("File", |ui| self.file_menu(ui));
            ui.menu_button("Edit", |ui| {
                if ui
                    .add_enabled(
                        self.history.can_undo(),
                        egui::Button::new("Undo").shortcut_text("Ctrl+Z"),
                    )
                    .clicked()
                {
                    self.history.undo(&mut self.scene);
                }
                if ui
                    .add_enabled(
                        self.history.can_redo(),
                        egui::Button::new("Redo").shortcut_text("Ctrl+Shift+Z"),
                    )
                    .clicked()
                {
                    self.history.redo(&mut self.scene);
                }
                ui.separator();
                let has = self.scene.selected.is_some();
                if ui
                    .add_enabled(
                        has,
                        egui::Button::new("Duplicate layer").shortcut_text("Ctrl+D"),
                    )
                    .clicked()
                {
                    self.scene.duplicate_selected();
                }
                if ui
                    .add_enabled(has, egui::Button::new("Delete layer").shortcut_text("Del"))
                    .clicked()
                {
                    self.scene.delete_selected();
                }
                if ui
                    .add(egui::Button::new("Deselect").shortcut_text("Esc"))
                    .clicked()
                {
                    self.scene.selected = None;
                    self.sky_selected = false;
                }
            });
            ui.menu_button("View", |ui| {
                ui.checkbox(&mut self.show_grid, "Ground grid");
                ui.checkbox(&mut self.shadows, "Shadows");
                ui.checkbox(&mut self.animate_clouds, "Animate clouds");
                ui.separator();
                if ui
                    .add(egui::Button::new("Frame selection").shortcut_text("F"))
                    .clicked()
                {
                    self.frame_selected();
                }
                if ui.button("Frame all").clicked() {
                    self.scene.selected = None;
                    self.frame_selected();
                }
                if ui.button("Face the sun").clicked() {
                    self.face_sun();
                }
                if ui.button("Reset camera").clicked() {
                    self.camera = Camera::default();
                }
                ui.separator();
                ui.add(
                    egui::Slider::new(&mut self.camera.fov_deg, 20.0..=100.0).text("Field of view"),
                );
            });
            ui.separator();
            if icon_button(ui, Icon::Frame, true, "Frame all").clicked() {
                self.scene.selected = None;
                self.frame_selected();
            }
            if icon_button(ui, Icon::Undo, self.history.can_undo(), "Undo (Ctrl+Z)").clicked() {
                self.history.undo(&mut self.scene);
            }
            if icon_button(
                ui,
                Icon::Redo,
                self.history.can_redo(),
                "Redo (Ctrl+Shift+Z)",
            )
            .clicked()
            {
                self.history.redo(&mut self.scene);
            }
        });
    }

    // ------------------------------------------------------------ library

    pub(crate) fn library_panel(&mut self, ui: &mut egui::Ui) {
        header(ui, "Library", |_| {});
        padded(ui, |ui| {
            ui.horizontal(|ui| {
                for (t, label) in [
                    (Tab::Shapes, "Shapes"),
                    (Tab::Models, "Models"),
                    (Tab::Terrains, "Terrains"),
                    (Tab::Skies, "Skies"),
                ] {
                    ui.selectable_value(&mut self.tab, t, label);
                }
            });
            ui.add_space(4.0);
            if self.tab == Tab::Shapes {
                self.shapes_tab(ui);
                return;
            }
            if self.data_dir.is_none() || (self.tab == Tab::Skies && self.libraries.is_empty()) {
                ui.add_space(12.0);
                ui.label(
                    "No Bryce library yet. If you own the Bryce 3D CD, import its skies, \
                     models and terrains from the disc or a disc image of it.",
                );
                ui.add_space(4.0);
                if ui
                    .add(egui::Button::new("Import Bryce 3D CD…").fill(ACCENT))
                    .clicked()
                {
                    self.open_disc_import(ui.ctx());
                }
                ui.add_space(6.0);
                ui.weak("You can still drop your own OBJ, DXF or TIFF files onto the window.");
                return;
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.search)
                    .hint_text("Search…")
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(4.0);
            let needle = self.search.to_lowercase();
            match self.tab {
                Tab::Skies => self.skies_tab(ui, &needle),
                Tab::Models => self.assets_tab(ui, &needle, AssetKind::Model),
                Tab::Terrains => self.assets_tab(ui, &needle, AssetKind::Terrain),
                Tab::Shapes => {}
            }
        });
    }

    fn shapes_tab(&mut self, ui: &mut egui::Ui) {
        ui.weak("Click a shape to add it as a new layer.");
        ui.add_space(4.0);
        let mut add = None;
        if self.shape_thumbs.is_empty() {
            self.shape_thumbs = shape_thumbnails(ui.ctx());
        }
        let (cols, cell) = grid_cells(ui.available_width());
        for (row, chunk) in Primitive::ALL.chunks(cols).enumerate() {
            ui.horizontal(|ui| {
                for (j, &p) in chunk.iter().enumerate() {
                    let pic = self.shape_thumbs.get(row * cols + j).map(TileImage::Ready);
                    let resp = thumb_tile(ui, cell, pic.unwrap_or(TileImage::Loading), p.name());
                    if resp
                        .on_hover_text(format!("Add a {}", p.name().to_lowercase()))
                        .clicked()
                    {
                        add = Some(p);
                    }
                }
            });
            ui.add_space(2.0);
        }
        if let Some(p) = add {
            self.add_primitive(p);
        }
        ui.add_space(12.0);
        ui.weak("Import your own: drop OBJ, DXF (3DFACE) or greyscale TIFF terrain files onto the window.");
    }

    fn assets_tab(&mut self, ui: &mut egui::Ui, needle: &str, kind: AssetKind) {
        let paths = self
            .assets
            .iter()
            .filter(|a| a.kind == kind)
            .map(|a| a.path.clone())
            .collect();
        let thumbs = match kind {
            AssetKind::Model => &mut self.model_thumbs,
            AssetKind::Terrain => &mut self.terrain_thumbs,
        };
        thumbs.start(ui.ctx(), paths);
        let mut add = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                let items: Vec<_> = self
                    .assets
                    .iter()
                    .filter(|a| {
                        a.kind == kind
                            && (needle.is_empty() || a.name.to_lowercase().contains(needle))
                    })
                    .collect();
                if items.is_empty() {
                    ui.weak("Nothing matches.");
                }
                let (cols, cell) = grid_cells(ui.available_width());
                for group in items.chunk_by(|a, b| a.group == b.group) {
                    ui.add_space(4.0);
                    ui.strong(&group[0].group);
                    for row in group.chunks(cols) {
                        ui.horizontal(|ui| {
                            for a in row {
                                let thumbs = match kind {
                                    AssetKind::Model => &mut self.model_thumbs,
                                    AssetKind::Terrain => &mut self.terrain_thumbs,
                                };
                                let pic = match thumbs.get(&a.path) {
                                    Thumb::Loading => TileImage::Loading,
                                    Thumb::Failed => TileImage::Failed,
                                    Thumb::Ready(t) => TileImage::Ready(t),
                                };
                                let resp = thumb_tile(ui, cell, pic, &a.name);
                                if resp
                                    .on_hover_ui(|ui| preview_tooltip(ui, thumbs, &a.path, &a.name))
                                    .clicked()
                                {
                                    add = Some(a.path.clone());
                                }
                            }
                        });
                        ui.add_space(2.0);
                    }
                }
            });
        if let Some(p) = add {
            self.add_file(&p);
        }
    }

    /// Bryce's own preset thumbnails in a grid, one collapsible group per library.
    fn skies_tab(&mut self, ui: &mut egui::Ui, needle: &str) {
        let mut clicked = None;
        let current = self.current.as_ref().and_then(|c| c.origin);
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                for (li, lib) in self.libraries.iter().enumerate() {
                    let matches: Vec<_> = lib
                        .presets
                        .iter()
                        .enumerate()
                        .filter(|(_, p)| {
                            needle.is_empty() || p.name.to_lowercase().contains(needle)
                        })
                        .collect();
                    if matches.is_empty() {
                        continue;
                    }
                    egui::CollapsingHeader::new(format!("{}  ({})", lib.name, matches.len()))
                        .id_salt(li)
                        .default_open(li == 0 || !needle.is_empty())
                        .show(ui, |ui| {
                            // Size cells from the indented width inside the group, or the rows
                            // overflow and the resizable panel keeps growing.
                            let avail = ui.available_width() - 1.0;
                            let cols = ((avail + 6.0) / 100.0).floor().max(1.0) as usize;
                            let cell_w = ((avail - 6.0 * (cols - 1) as f32) / cols as f32).floor();
                            let img = vec2(cell_w, cell_w * 86.0 / 130.0);
                            for chunk in matches.chunks(cols) {
                                ui.horizontal(|ui| {
                                    for &(pi, p) in chunk {
                                        let name = if p.name.trim().is_empty() {
                                            "(unnamed)"
                                        } else {
                                            p.name.as_str()
                                        };
                                        let (rect, resp) = ui.allocate_exact_size(
                                            vec2(cell_w, img.y + 18.0),
                                            Sense::click(),
                                        );
                                        let pic = Rect::from_min_size(rect.min, img);
                                        let painter = ui.painter();
                                        match self.sky_thumbs.get(li).and_then(|l| l.get(pi)) {
                                            Some(Some(t)) => {
                                                painter.image(
                                                    t.id(),
                                                    pic,
                                                    Rect::from_min_max(
                                                        pos2(0.0, 0.0),
                                                        pos2(1.0, 1.0),
                                                    ),
                                                    Color32::WHITE,
                                                );
                                            }
                                            _ => {
                                                painter.rect_filled(
                                                    pic,
                                                    2.0,
                                                    color32(p.sky.horizon_color.0),
                                                );
                                            }
                                        }
                                        let selected = current == Some((li, pi));
                                        let outline = if selected {
                                            Stroke::new(2.0, ACCENT)
                                        } else if resp.hovered() {
                                            Stroke::new(1.0, Color32::from_gray(200))
                                        } else {
                                            Stroke::new(1.0, Color32::from_gray(20))
                                        };
                                        painter.rect_stroke(
                                            pic,
                                            2.0,
                                            outline,
                                            egui::StrokeKind::Inside,
                                        );
                                        let galley = painter.layout(
                                            name.to_owned(),
                                            egui::FontId::proportional(11.0),
                                            if selected {
                                                Color32::WHITE
                                            } else {
                                                Color32::from_gray(180)
                                            },
                                            cell_w,
                                        );
                                        let text_rect = Rect::from_min_size(
                                            pos2(rect.left(), pic.bottom() + 2.0),
                                            vec2(cell_w, 14.0),
                                        );
                                        painter.with_clip_rect(text_rect).galley(
                                            text_rect.min,
                                            galley,
                                            Color32::WHITE,
                                        );
                                        let resp = resp.on_hover_text(format!(
                                            "{name}\n{}",
                                            p.sky.mode().name()
                                        ));
                                        if resp.clicked() {
                                            clicked = Some((li, pi));
                                        }
                                    }
                                });
                                ui.add_space(2.0);
                            }
                        });
                }
            });
        if let Some((l, i)) = clicked {
            self.select_sky(l, i);
            self.scene.selected = None;
            self.sky_selected = true;
        }
    }

    // ------------------------------------------------------------ layers

    pub(crate) fn layers_panel(&mut self, ui: &mut egui::Ui) {
        let mut actions = Vec::new();
        let sel = self.scene.selected;
        header(ui, "Layers", |_| {});

        // Toolbar along the bottom edge, like a layers palette.
        egui::Panel::bottom("layer_tools")
            .frame(
                egui::Frame::NONE
                    .fill(HEADER_BG)
                    .inner_margin(egui::Margin::symmetric(6, 2)),
            )
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let add = icon_button(ui, Icon::Plus, true, "Add a shape");
                    egui::Popup::menu(&add).show(|ui| {
                        for p in Primitive::ALL {
                            if ui.button(p.name()).clicked() {
                                self.add_primitive(p);
                            }
                        }
                        ui.separator();
                        if ui.button("Models…").clicked() {
                            self.tab = Tab::Models;
                        }
                        if ui.button("Terrains…").clicked() {
                            self.tab = Tab::Terrains;
                        }
                    });
                    let has = sel.is_some();
                    if icon_button(ui, Icon::Duplicate, has, "Duplicate layer (Ctrl+D)").clicked()
                        && let Some(i) = sel
                    {
                        actions.push(LayerAction::Duplicate(i));
                    }
                    let n = self.scene.objects.len();
                    if icon_button(
                        ui,
                        Icon::Up,
                        sel.is_some_and(|i| i + 1 < n),
                        "Move layer up",
                    )
                    .clicked()
                        && let Some(i) = sel
                    {
                        actions.push(LayerAction::Move { from: i, to: i + 1 });
                    }
                    if icon_button(
                        ui,
                        Icon::Down,
                        sel.is_some_and(|i| i > 0),
                        "Move layer down",
                    )
                    .clicked()
                        && let Some(i) = sel
                    {
                        actions.push(LayerAction::Move { from: i, to: i - 1 });
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let deletable = sel.is_some_and(|i| !self.scene.objects[i].locked);
                        if icon_button(ui, Icon::Trash, deletable, "Delete layer (Del)").clicked()
                            && let Some(i) = sel
                        {
                            actions.push(LayerAction::Delete(i));
                        }
                    });
                });
            });

        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let n = self.scene.objects.len();
                // Newest layer on top, as in an image editor's layer stack.
                let mut rows: Vec<(usize, Rect)> = Vec::with_capacity(n);
                for i in (0..n).rev() {
                    let rect = self.layer_row(ui, i, &mut actions);
                    rows.push((i, rect));
                }
                self.sky_row(ui, &mut actions);
                if n == 0 {
                    ui.add_space(8.0);
                    ui.vertical_centered(|ui| {
                        ui.weak("No layers yet. Add shapes, models or\nterrains from the Library.");
                    });
                }
                self.layer_drag_feedback(ui, &rows, &mut actions);
            });

        for a in actions {
            match a {
                LayerAction::Select(i) => self.select_object(Some(i)),
                LayerAction::SelectSky => {
                    self.scene.selected = None;
                    self.sky_selected = true;
                }
                LayerAction::Delete(i) => self.scene.delete(i),
                LayerAction::Duplicate(i) => self.scene.duplicate(i),
                LayerAction::Move { from, to } => self.scene.move_layer(from, to),
                LayerAction::Frame(i) => {
                    self.select_object(Some(i));
                    self.frame_selected();
                }
            }
        }
    }

    /// One layer row: visibility, lock, swatch, name, and a delete button on hover.
    fn layer_row(&mut self, ui: &mut egui::Ui, i: usize, actions: &mut Vec<LayerAction>) -> Rect {
        let selected = self.scene.selected == Some(i);
        let dragging = self.layer_drag == Some(i);
        let (rect, resp) =
            ui.allocate_exact_size(vec2(ui.available_width(), 32.0), Sense::click_and_drag());
        let id = ui.make_persistent_id(("layer", i));
        let o = &mut self.scene.objects[i];
        let hovered = resp.hovered() || resp.contains_pointer();

        let p = ui.painter();
        let bg = if selected {
            ROW_SELECTED
        } else if hovered {
            ROW_HOVER
        } else {
            Color32::TRANSPARENT
        };
        p.rect_filled(rect, 0.0, bg);
        p.line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            Stroke::new(1.0, Color32::from_rgb(32, 32, 35)),
        );

        let eye = Rect::from_min_size(rect.min, vec2(28.0, rect.height()));
        let lock = Rect::from_min_size(pos2(eye.right(), rect.top()), vec2(22.0, rect.height()));
        let swatch =
            Rect::from_center_size(pos2(lock.right() + 14.0, rect.center().y), vec2(20.0, 20.0));
        let trash = Rect::from_min_size(
            pos2(rect.right() - 28.0, rect.top()),
            vec2(28.0, rect.height()),
        );
        let name = Rect::from_min_max(
            pos2(swatch.right() + 8.0, rect.top()),
            pos2(trash.left() - 2.0, rect.bottom()),
        );

        // Separator between the toggle column and the layer itself, like a layers palette.
        p.line_segment(
            [
                pos2(eye.right(), rect.top() + 6.0),
                pos2(eye.right(), rect.bottom() - 6.0),
            ],
            Stroke::new(1.0, Color32::from_rgb(60, 60, 66)),
        );
        p.rect_filled(swatch, 3.0, color32(o.color));
        p.rect_stroke(
            swatch,
            3.0,
            Stroke::new(1.0, Color32::from_gray(25)),
            egui::StrokeKind::Inside,
        );

        let eye_resp = ui
            .interact(eye, id.with("eye"), Sense::click())
            .on_hover_text(if o.visible {
                "Hide layer"
            } else {
                "Show layer"
            });
        let eye_col = if eye_resp.hovered() {
            Color32::WHITE
        } else {
            ICON
        };
        paint_icon(
            ui.painter(),
            eye,
            Icon::Eye(o.visible),
            if o.visible { eye_col } else { ICON_DIM },
        );
        if eye_resp.clicked() {
            o.visible = !o.visible;
        }

        let lock_resp = ui
            .interact(lock, id.with("lock"), Sense::click())
            .on_hover_text(if o.locked {
                "Unlock layer"
            } else {
                "Lock layer: can't be picked, moved or deleted"
            });
        if o.locked || lock_resp.hovered() {
            let c = if o.locked { ICON } else { ICON_DIM };
            paint_icon(ui.painter(), lock, Icon::Lock(o.locked), c);
        }
        if lock_resp.clicked() {
            o.locked = !o.locked;
        }

        if self.renaming == Some(i) {
            let edit = ui.put(
                name.shrink2(vec2(0.0, 5.0)),
                egui::TextEdit::singleline(&mut o.name).id(id.with("rename")),
            );
            if !edit.has_focus() && !edit.lost_focus() {
                edit.request_focus();
            }
            if edit.lost_focus() {
                self.renaming = None;
                if o.name.trim().is_empty() {
                    o.name = "Layer".into();
                }
            }
        } else {
            let color = if !o.visible {
                Color32::from_gray(120)
            } else if selected {
                Color32::WHITE
            } else {
                Color32::from_gray(215)
            };
            let galley = ui.painter().layout_no_wrap(
                o.name.clone(),
                egui::FontId::proportional(13.5),
                color,
            );
            let pos = pos2(name.left(), name.center().y - galley.size().y / 2.0);
            ui.painter().with_clip_rect(name).galley(pos, galley, color);
        }

        if (hovered || selected) && !o.locked {
            let t = ui
                .interact(trash, id.with("trash"), Sense::click())
                .on_hover_text("Delete layer");
            paint_icon(
                ui.painter(),
                trash,
                Icon::Trash,
                if t.hovered() { Color32::WHITE } else { ICON },
            );
            if t.clicked() {
                actions.push(LayerAction::Delete(i));
            }
        }

        if dragging {
            ui.painter()
                .rect_filled(rect, 0.0, Color32::from_black_alpha(110));
        }
        if resp.clicked() {
            actions.push(LayerAction::Select(i));
        }
        if resp.double_clicked() {
            self.renaming = Some(i);
        }
        if resp.drag_started() {
            self.layer_drag = Some(i);
            actions.push(LayerAction::Select(i));
        }
        let locked = self.scene.objects[i].locked;
        resp.on_hover_text("Click to select · double-click to rename · drag to reorder")
            .context_menu(|ui| {
                if ui.button("Rename").clicked() {
                    self.renaming = Some(i);
                    ui.close();
                }
                if ui.button("Duplicate").clicked() {
                    actions.push(LayerAction::Duplicate(i));
                    ui.close();
                }
                if ui.button("Frame in view").clicked() {
                    actions.push(LayerAction::Frame(i));
                    ui.close();
                }
                ui.separator();
                if ui.button("Bring to top").clicked() {
                    actions.push(LayerAction::Move {
                        from: i,
                        to: usize::MAX,
                    });
                    ui.close();
                }
                if ui.button("Send to bottom").clicked() {
                    actions.push(LayerAction::Move { from: i, to: 0 });
                    ui.close();
                }
                ui.separator();
                if ui
                    .add_enabled(!locked, egui::Button::new("Delete"))
                    .clicked()
                {
                    actions.push(LayerAction::Delete(i));
                    ui.close();
                }
            });
        rect
    }

    /// The sky: a permanent bottom layer, like an image's background layer.
    fn sky_row(&mut self, ui: &mut egui::Ui, actions: &mut Vec<LayerAction>) {
        let (rect, resp) = ui.allocate_exact_size(vec2(ui.available_width(), 36.0), Sense::click());
        let p = ui.painter();
        let bg = if self.sky_selected {
            ROW_SELECTED
        } else if resp.hovered() {
            ROW_HOVER
        } else {
            Color32::TRANSPARENT
        };
        p.rect_filled(rect, 0.0, bg);
        let thumb = Rect::from_min_size(rect.min + vec2(50.0, 5.0), vec2(39.0, 26.0));
        let (name, tex) = match &self.current {
            Some(c) => (
                format!("Sky · {}", c.name.trim()),
                c.origin.and_then(|o| sky_thumb(&self.sky_thumbs, o)),
            ),
            None => ("Sky · default".to_owned(), None),
        };
        match tex {
            Some(t) => {
                p.image(
                    t.id(),
                    thumb,
                    Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            None => {
                p.rect_filled(thumb, 2.0, Color32::from_rgb(90, 140, 210));
            }
        }
        p.rect_stroke(
            thumb,
            2.0,
            Stroke::new(1.0, Color32::from_gray(25)),
            egui::StrokeKind::Inside,
        );
        let lock = Rect::from_min_size(
            pos2(rect.left() + 28.0, rect.top()),
            vec2(22.0, rect.height()),
        );
        paint_icon(p, lock, Icon::Lock(true), ICON_DIM);
        p.text(
            pos2(thumb.right() + 8.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            name,
            egui::FontId::proportional(13.5),
            if self.sky_selected {
                Color32::WHITE
            } else {
                Color32::from_gray(215)
            },
        );
        if resp
            .on_hover_text("The scene's sky, always at the bottom. Pick presets in Library › Skies")
            .clicked()
        {
            actions.push(LayerAction::SelectSky);
        }
    }

    /// While a layer is being dragged, shows where it will land and moves it on release.
    fn layer_drag_feedback(
        &mut self,
        ui: &mut egui::Ui,
        rows: &[(usize, Rect)],
        actions: &mut Vec<LayerAction>,
    ) {
        let Some(from) = self.layer_drag else {
            return;
        };
        if from >= self.scene.objects.len() || rows.is_empty() {
            self.layer_drag = None;
            return;
        }
        let Some(pointer) = ui.input(|i| i.pointer.interact_pos()) else {
            return;
        };
        // Display slot: 0 = above the top row … rows.len() = below the bottom row.
        let slot = rows
            .iter()
            .position(|(_, r)| pointer.y < r.center().y)
            .unwrap_or(rows.len());
        let y = if slot < rows.len() {
            rows[slot].1.top()
        } else {
            rows[rows.len() - 1].1.bottom()
        };
        let (l, r) = (rows[0].1.left(), rows[0].1.right());
        ui.painter().line_segment(
            [pos2(l + 4.0, y), pos2(r - 4.0, y)],
            Stroke::new(2.5, ACCENT),
        );
        ui.painter().circle_filled(pos2(l + 5.0, y), 3.5, ACCENT);
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);

        if ui.input(|i| !i.pointer.primary_down()) {
            self.layer_drag = None;
            let n = rows.len();
            let display_from = n - 1 - from;
            let display_to = if slot > display_from { slot - 1 } else { slot };
            if display_to != display_from {
                actions.push(LayerAction::Move {
                    from,
                    to: n - 1 - display_to,
                });
            }
        }
    }

    // ------------------------------------------------------------ properties

    pub(crate) fn properties_panel(&mut self, ui: &mut egui::Ui) {
        header(ui, "Properties", |_| {});
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                padded(ui, |ui| {
                    if self.scene.selected.is_some_and(|i| i < self.scene.objects.len()) {
                        self.object_editor(ui);
                    } else if self.sky_selected {
                        self.sky_editor(ui);
                    } else {
                        ui.add_space(6.0);
                        ui.weak("Select a layer to edit it: click it in the Layers panel or in the viewport.");
                        ui.add_space(8.0);
                        if ui.button("Edit the sky").clicked() {
                            self.sky_selected = true;
                        }
                    }
                });
            });
    }

    fn object_editor(&mut self, ui: &mut egui::Ui) {
        let Some(i) = self
            .scene
            .selected
            .filter(|&i| i < self.scene.objects.len())
        else {
            return;
        };
        let uniform = &mut self.uniform_scale;
        let o = &mut self.scene.objects[i];
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            ui.painter().rect_filled(r, 3.0, color32(o.color));
            ui.add(egui::TextEdit::singleline(&mut o.name).desired_width(f32::INFINITY));
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut o.visible, "Visible");
            ui.checkbox(&mut o.locked, "Locked");
            ui.weak(format!("{} triangles", o.mesh.triangle_count()));
        });
        ui.add_space(4.0);
        let (mut ground, mut stand) = (false, false);
        ui.add_enabled_ui(!o.locked, |ui| {
            section(ui, "Transform", |ui| {
                row(ui, "Position", |ui| {
                    vec3_edit(ui, &mut o.position, 0.25, None);
                    ui.response()
                });
                row(ui, "Rotation", |ui| {
                    vec3_edit(ui, &mut o.rotation, 1.0, Some("°"));
                    ui.response()
                });
                ui.label("Size");
                if *uniform {
                    let mut s = o.scale.max_element();
                    if ui
                        .add(
                            egui::DragValue::new(&mut s)
                                .speed(0.1)
                                .range(0.01..=10000.0),
                        )
                        .changed()
                    {
                        let k = s / o.scale.max_element().max(1e-6);
                        o.scale *= k;
                    }
                } else {
                    vec3_edit(ui, &mut o.scale, 0.1, None);
                    o.scale = o.scale.max(Vec3::splat(0.01));
                }
                ui.end_row();
                ui.label("");
                ui.checkbox(uniform, "Uniform size");
                ui.end_row();
            });
            section(ui, "Appearance", |ui| {
                row(ui, "Colour", |ui| ui.color_edit_button_rgb(&mut o.color));
            });
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ground = ui.button("Drop to ground").clicked();
                stand = ui
                    .button("Stand up")
                    .on_hover_text("Rotate 90° about X: fixes Z-up models")
                    .clicked();
            });
        });
        if stand {
            o.rotation.x = (o.rotation.x - 90.0).rem_euclid(360.0);
            o.drop_to_ground();
        }
        if ground {
            o.drop_to_ground();
        }
    }

    fn sky_editor(&mut self, ui: &mut egui::Ui) {
        let Some(cur) = &mut self.current else {
            ui.weak("Using a default sky. Extract the CD to browse Bryce's sky presets.");
            return;
        };
        ui.horizontal(|ui| {
            ui.strong(cur.name.trim());
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some((l, i)) = cur.origin
                    && ui
                        .button("Revert")
                        .on_hover_text("Discard edits to this preset")
                        .clicked()
                {
                    let p = &self.libraries[l].presets[i];
                    cur.sky = p.sky.clone();
                    if let Some(s) = &p.sun {
                        cur.sun = s.clone();
                    }
                }
            });
        });
        if let Some(t) = cur.origin.and_then(|o| sky_thumb(&self.sky_thumbs, o)) {
            let w = ui.available_width().min(260.0);
            ui.add(
                egui::Image::new(t)
                    .fit_to_exact_size(vec2(w, w * 86.0 / 130.0))
                    .corner_radius(3),
            )
            .on_hover_text("Bryce's own render of this preset, for comparison");
            ui.weak("Bryce's preview of the original preset");
        }
        ui.add_space(4.0);
        let (s, sun) = (&mut cur.sky, &mut cur.sun);

        let mut mode = s.mode();
        section(ui, "Sky", |ui| {
            row(ui, "Mode", |ui| {
                egui::ComboBox::from_id_salt("sky-mode")
                    .selected_text(mode.name())
                    .show_ui(ui, |ui| {
                        for m in SkyMode::ALL {
                            ui.selectable_value(&mut mode, m, m.name());
                        }
                    })
                    .response
            });
            match mode {
                SkyMode::Custom => {
                    color(ui, "Sky", &mut s.base_color);
                    color(ui, "Horizon", &mut s.horizon_color);
                }
                SkyMode::AtmosphereOff => color(ui, "Background", &mut s.default_color),
                SkyMode::Soft | SkyMode::Darker => {
                    ui.label("");
                    ui.weak("Colours follow the sun");
                    ui.end_row();
                }
            }
            color(ui, "Dome wash", &mut s.dome_color);
            color(ui, "Ambient", &mut s.ambient_color);
        });
        if mode != s.mode() {
            s.set_mode(mode);
        }

        section(ui, "Sun", |ui| {
            let d = sun.direction;
            let mut elev = d[1].clamp(-1.0, 1.0).asin().to_degrees();
            let mut azim = d[0].atan2(d[2]).to_degrees();
            let mut changed = row(ui, "Azimuth", |ui| {
                ui.add(egui::Slider::new(&mut azim, -180.0..=180.0).suffix("°"))
            })
            .changed();
            changed |= row(ui, "Elevation", |ui| {
                ui.add(egui::Slider::new(&mut elev, -90.0..=90.0).suffix("°"))
            })
            .changed();
            if changed {
                let (e, a) = (elev.to_radians(), azim.to_radians());
                sun.direction = [e.cos() * a.sin(), e.sin(), e.cos() * a.cos()];
            }
            slider(ui, "Intensity", &mut sun.intensity, 0.0..=3.0);
            color(ui, "Light", &mut sun.light_color);
            color(ui, "Disc", &mut sun.disc_color);
            color(ui, "Halo", &mut sun.halo_color);
            slider(ui, "Shadows", &mut s.shadow_intensity, 0.0..=1.0);
        });

        section(ui, "Clouds", |ui| {
            let (mut cumulus, mut stratus) = s.cloud_layers();
            row(ui, "Layers", |ui| {
                ui.horizontal(|ui| {
                    ui.checkbox(&mut cumulus, "Cumulus");
                    ui.checkbox(&mut stratus, "Stratus");
                })
                .response
            });
            if (cumulus, stratus) != s.cloud_layers() {
                s.set(flag::CUMULUS, cumulus);
                s.set(flag::STRATUS, stratus);
                s.set(flag::CLOUDS, cumulus || stratus);
            }
            slider(ui, "Cover", &mut s.cloud_cover, -1.0..=2.5);
            slider(ui, "Frequency", &mut s.cloud_frequency, 0.0..=1.0);
            slider(ui, "Amplitude", &mut s.cloud_amplitude, -5.0..=5.0);
            slider(ui, "Height", &mut s.cloud_height, 1.0..=100.0);
            color(ui, "Cumulus", &mut s.cumulus_color);
            color(ui, "Stratus", &mut s.cirrus_color);
        });

        section(ui, "Atmosphere", |ui| {
            slider(ui, "Haze", &mut s.haze_amount, 0.0..=5.0);
            color(ui, "Haze colour", &mut s.haze_color);
            slider(ui, "Fog", &mut s.fog_amount, 0.0..=1.0);
            slider(ui, "Fog height", &mut s.fog_height, 0.0..=5.0);
            color(ui, "Fog colour", &mut s.fog_color);
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grid_cells_fit_the_width() {
        for w in [0.0f32, 50.0, 160.0, 200.0, 260.0, 340.0, 600.0, 2000.0] {
            let (cols, cell) = grid_cells(w);
            assert!((2..=4).contains(&cols), "{w}: {cols}");
            assert!(cell >= 16.0);
            // Fits whenever the panel is wide enough for the minimum cell.
            if w >= 2.0 * 16.0 + 7.0 {
                assert!(cols as f32 * cell + 6.0 * (cols - 1) as f32 <= w, "{w}");
            }
        }
        assert_eq!(grid_cells(260.0).0, 3);
        assert_eq!(grid_cells(120.0).0, 2);
        assert_eq!(grid_cells(1000.0).0, 4);
    }
}
