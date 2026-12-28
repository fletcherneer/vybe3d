//! The editor's panels: Library (left), Properties + Layers (right), the menu bar, and the
//! painted icons and theme they share. Layout follows familiar creative-app conventions: the
//! scene is a stack of layers with visibility and lock toggles, drag-to-reorder and per-layer
//! actions, and Properties shows whatever layer is selected.

use eframe::egui::{self, Color32, Pos2, Rect, Sense, Stroke, pos2, vec2};
use glam::Vec3;
use vybe_formats::Rgb;
use vybe_formats::sky::{SkyMode, flag};

use crate::app::{App, Tab};
use crate::library::{Preset, PresetLibrary};
use crate::thumbs::Thumb;
use vybe_core::camera::Camera;
use vybe_core::import::AssetKind;
use vybe_core::mesh::Primitive;
use vybe_core::plane::PlaneKind;

pub mod material;
pub mod terrain;
pub mod texture;
pub mod theme;
mod theme_picker;

/// Texture coordinates covering a whole image.
const FULL_UV: Rect = Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0));

/// A full-width panel title strip, e.g. "LAYERS".
fn header(ui: &mut egui::Ui, title: &str, right: impl FnOnce(&mut egui::Ui)) {
    let (rect, _) = ui.allocate_exact_size(
        vec2(ui.available_width(), theme::PANEL_TITLE_HEIGHT),
        Sense::hover(),
    );
    ui.painter()
        .rect_filled(rect, 0.0, theme::colors(ui.visuals()).header);
    ui.painter().text(
        rect.left_center() + vec2(10.0, 0.0),
        egui::Align2::LEFT_CENTER,
        title.to_uppercase(),
        egui::FontId::proportional(theme::FONT_TITLE),
        theme::colors(ui.visuals()).text_muted,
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
            p.rect_filled(
                b,
                1.0,
                theme::colors(&p.ctx().global_style().visuals).header,
            );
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
    let (rect, resp) = ui.allocate_exact_size(theme::ICON_BUTTON, sense);
    if enabled && resp.hovered() {
        ui.painter()
            .rect_filled(rect, theme::RADIUS, theme::colors(ui.visuals()).row_hover);
    }
    paint_icon(
        ui.painter(),
        rect,
        icon,
        if enabled {
            theme::colors(ui.visuals()).icon
        } else {
            theme::colors(ui.visuals()).icon_dim
        },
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
    /// A drawing we made of a bare shape, tinted to stand out from the theme's tile.
    Shape(&'a egui::TextureHandle),
}

/// A clickable square picture for the Library's grids, with a caption underneath when `label`
/// is `Some`.
fn thumb_tile(ui: &mut egui::Ui, cell: f32, pic: TileImage, label: Option<&str>) -> egui::Response {
    let caption = if label.is_some() {
        theme::CAPTION_HEIGHT
    } else {
        0.0
    };
    let (rect, resp) = ui.allocate_exact_size(vec2(cell, cell + caption), Sense::click());
    let frame = Rect::from_min_size(rect.min, vec2(cell, cell));
    let painter = ui.painter();
    let bg = if resp.hovered() {
        theme::colors(ui.visuals()).row_hover
    } else {
        theme::colors(ui.visuals()).well
    };
    painter.rect_filled(frame, theme::RADIUS, bg);
    let placeholder = |text: &str| {
        painter.text(
            frame.center(),
            egui::Align2::CENTER_CENTER,
            text,
            egui::FontId::proportional(theme::FONT_NOTICE),
            theme::colors(ui.visuals()).icon_dim,
        )
    };
    match pic {
        TileImage::Ready(t) => {
            painter.image(t.id(), frame.shrink(cell * 0.08), FULL_UV, theme::UNTINTED);
        }
        TileImage::Shape(t) => {
            let tint = theme::colors(ui.visuals()).shape_tint;
            painter.image(t.id(), frame.shrink(cell * 0.08), FULL_UV, tint);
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
            Stroke::new(1.0, theme::colors(ui.visuals()).outline_hover),
            egui::StrokeKind::Inside,
        );
    }
    let Some(label) = label else {
        return resp;
    };
    let galley = painter.layout_no_wrap(
        label.to_owned(),
        egui::FontId::proportional(theme::FONT_CAPTION),
        theme::colors(ui.visuals()).text_muted,
    );
    let text = Rect::from_min_size(pos2(rect.left(), frame.bottom() + 2.0), vec2(cell, 14.0));
    let x = text.left() + ((cell - galley.size().x) / 2.0).max(0.0);
    painter
        .with_clip_rect(text)
        .galley(pos2(x, text.top()), galley, theme::UNTINTED);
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
    painter.rect_filled(rect, theme::RADIUS, theme::colors(ui.visuals()).well);
    let uv = FULL_UV;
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
            painter.image(id, rect.shrink(side * 0.04), uv, theme::UNTINTED);
        }
        None => {
            painter.text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "…",
                egui::FontId::proportional(theme::FONT_BANNER),
                theme::colors(ui.visuals()).icon_dim,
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
            let px = vybe_core::mesh::thumbnail(&p.mesh(), N, [0.86, 0.88, 0.92]);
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

/// A little picture of an infinite plane, `n`×`n` RGBA (transparent around it): a stretch of
/// it in perspective, below the eye for ground and water, overhead for clouds.
pub fn plane_icon(kind: PlaneKind, n: usize) -> Vec<[u8; 4]> {
    let mut px = vec![[0u8; 4]; n * n];
    let f = n.max(1) as f32;
    for y in 0..n {
        for x in 0..n {
            let (u, v) = ((x as f32 + 0.5) / f, (y as f32 + 0.5) / f);
            // Depth across the band: 0 at the far edge, 1 at the near one.
            let (band, depth) = match kind {
                PlaneKind::Cloud => (v < 0.45, (0.45 - v) / 0.35),
                _ => (v > 0.55, (v - 0.55) / 0.35),
            };
            if !band || depth > 1.0 {
                continue;
            }
            // The band narrows towards the horizon.
            let half = 0.2 + 0.3 * depth;
            if (u - 0.5).abs() > half {
                continue;
            }
            let along = (u - 0.5) / half; // -1..1 across
            let rows = (1.0 / (depth + 0.15)).fract(); // perspective stripes
            let c: [f32; 3] = match kind {
                PlaneKind::Ground => {
                    let line = ((along * 3.0).fract().abs() < 0.08) || rows < 0.12;
                    if line {
                        [0.72, 0.68, 0.58]
                    } else {
                        [0.52, 0.47, 0.38]
                    }
                }
                PlaneKind::Water => {
                    let wave = ((along * 6.0 + rows * 6.0).sin() * 0.5 + 0.5) * 0.25;
                    [0.15 + wave, 0.4 + wave, 0.65 + wave * 0.5]
                }
                PlaneKind::Cloud => {
                    let puff = ((along * 5.0).sin() * (rows * 9.0).cos()).abs();
                    let w = 0.75 + 0.25 * puff;
                    [w, w, w.min(1.0) * 0.98 + 0.02]
                }
            };
            let a = (depth * 4.0).min(1.0); // fade into the distance
            px[y * n + x] = [
                (c[0] * 255.0) as u8,
                (c[1] * 255.0) as u8,
                (c[2] * 255.0) as u8,
                (a * 255.0) as u8,
            ];
        }
    }
    px
}

/// The Library's pictures of the infinite planes, in [`PlaneKind::ALL`] order.
pub fn plane_thumbnails(ctx: &egui::Context) -> Vec<egui::TextureHandle> {
    const N: usize = 96;
    PlaneKind::ALL
        .into_iter()
        .map(|k| {
            let rgba: Vec<u8> = plane_icon(k, N).into_iter().flatten().collect();
            let image = egui::ColorImage::from_rgba_unmultiplied([N, N], &rgba);
            ctx.load_texture(
                format!("plane-{}", k.name()),
                image,
                egui::TextureOptions::LINEAR,
            )
        })
        .collect()
}

/// Bryce's thumbnail of each preset, per library (`None` where a preset has none).
pub type PresetThumbs = Vec<Vec<Option<egui::TextureHandle>>>;

/// Uploads the previews of every preset in `libraries`. `kind` keeps texture names apart.
pub fn preset_thumbnails<P: Preset>(
    ctx: &egui::Context,
    kind: &str,
    libraries: &[PresetLibrary<P>],
) -> PresetThumbs {
    libraries
        .iter()
        .enumerate()
        .map(|(li, lib)| {
            lib.presets
                .iter()
                .enumerate()
                .map(|(pi, p)| {
                    let img = p.preview()?;
                    let rgb: Vec<u8> = img.rgb.iter().flatten().copied().collect();
                    let image = egui::ColorImage::from_rgb([img.width, img.height], &rgb);
                    Some(ctx.load_texture(
                        format!("{kind}-{li}-{pi}"),
                        image,
                        egui::TextureOptions::LINEAR,
                    ))
                })
                .collect()
        })
        .collect()
}

fn preset_thumb(
    thumbs: &PresetThumbs,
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
    row(ui, label, |ui| color_edit(ui, &mut c.0));
}

/// A colour button for a colour as Bryce stores it: display (sRGB) values, 0..1. egui's picker
/// works in linear light, so convert on the way in and out, and write back only on an edit
/// (the picker's round trip would otherwise nudge the value every frame and look like an edit).
fn color_edit(ui: &mut egui::Ui, c: &mut [f32; 3]) -> egui::Response {
    let mut linear = to_picker(*c);
    let r = ui.color_edit_button_rgb(&mut linear);
    if r.changed() {
        *c = from_picker(linear);
    }
    r
}

fn to_picker(c: [f32; 3]) -> [f32; 3] {
    c.map(egui::ecolor::linear_from_gamma)
}

fn from_picker(c: [f32; 3]) -> [f32; 3] {
    c.map(egui::ecolor::gamma_from_linear)
}

fn slider<N: egui::emath::Numeric>(
    ui: &mut egui::Ui,
    label: &str,
    v: &mut N,
    range: std::ops::RangeInclusive<N>,
) {
    row(ui, label, |ui| ui.add(egui::Slider::new(v, range)));
}

fn color32(c: [f32; 3]) -> Color32 {
    let b = |v: f32| (v.clamp(0.0, 1.0) * 255.0).round() as u8;
    Color32::from_rgb(b(c[0]), b(c[1]), b(c[2]))
}

mod layers;
mod library;
mod menu;
pub mod preferences;
mod properties;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plane_icons_show_a_band_where_the_plane_is() {
        let n = 32;
        for k in PlaneKind::ALL {
            let px = plane_icon(k, n);
            assert_eq!(px.len(), n * n);
            let opaque = |rows: std::ops::Range<usize>| {
                rows.flat_map(|y| (0..n).map(move |x| (x, y)))
                    .filter(|&(x, y)| px[y * n + x][3] > 0)
                    .count()
            };
            // Clouds overhead, ground and water below the eye; corners stay clear.
            let (top, bottom) = (opaque(0..n / 2), opaque(n / 2..n));
            match k {
                PlaneKind::Cloud => assert!(top > 0 && bottom == 0, "{k:?}"),
                _ => assert!(bottom > 0 && top == 0, "{k:?}"),
            }
            assert_eq!(px[0][3], 0);
            assert_eq!(px[n * n - 1][3], 0);
        }
        assert!(plane_icon(PlaneKind::Water, 0).is_empty());
        assert_eq!(plane_icon(PlaneKind::Ground, 1).len(), 1);
    }

    #[test]
    fn colours_pass_through_the_picker_as_display_values() {
        // Bryce's mid grey is 0.5 on screen, so egui gets its linear equivalent.
        let l = to_picker([0.5, 0.0, 1.0]);
        assert!((l[0] - 0.214).abs() < 1e-3, "{l:?}");
        assert_eq!((l[1], l[2]), (0.0, 1.0));
        for v in [0.0, 0.1, 0.5, 0.8039, 1.0] {
            let back = from_picker(to_picker([v; 3]))[0];
            assert!((back - v).abs() < 1e-5, "{v} came back as {back}");
        }
    }

    /// Drawing a colour button must not change the colour: Properties compares materials with
    /// their preset (Revert) and undo watches for changes, so a drifting value looks like an
    /// edit.
    #[test]
    fn showing_a_colour_leaves_it_alone() {
        let ctx = egui::Context::default();
        let mut colours = [
            [0.8039216, 0.6784314, 0.14117648],
            [0.1, 0.9, 0.333],
            [0.5; 3],
        ];
        let before = colours;
        for _ in 0..3 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                for c in &mut colours {
                    color_edit(ui, c);
                }
            });
            out.textures_delta.clear();
        }
        assert_eq!(
            colours.map(|c| c.map(f32::to_bits)),
            before.map(|c| c.map(f32::to_bits))
        );
    }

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

#[cfg(test)]
mod glyph_tests {
    use eframe::egui;
    use std::path::Path;

    /// Every non-ASCII character in the app's code (comments aside), with the file it's in.
    fn special_characters(dir: &Path, out: &mut Vec<(char, String)>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                special_characters(&path, out);
                continue;
            }
            let code = std::fs::read_to_string(&path).unwrap();
            for line in code.lines().filter(|l| !l.trim_start().starts_with("//")) {
                for c in line.chars().filter(|c| !c.is_ascii()) {
                    out.push((c, path.display().to_string()));
                }
            }
        }
    }

    /// A character the font lacks shows as an empty box.
    #[test]
    fn the_ui_font_has_every_character_the_app_writes() {
        let mut used = Vec::new();
        special_characters(
            &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut used,
        );
        let ctx = egui::Context::default();
        ctx.run_ui(egui::RawInput::default(), |_| {})
            .textures_delta
            .clear();
        let font = egui::FontId::proportional(14.0);
        used.retain(|(c, _)| !ctx.fonts_mut(|f| f.has_glyph(&font, *c)));
        used.dedup();
        assert!(used.is_empty(), "not in the font: {used:?}");
    }
}
