//! The Terrain Editor: a floating window with the height map to paint on and the effects, over
//! the viewport, which shows the terrain changing.

use std::sync::Arc;

use eframe::egui::{self, Color32, ColorImage, Sense, Stroke, TextureOptions, vec2};
use vybe_core::scene::{Object, ObjectId, Source};
use vybe_core::terrain::{Brush, BrushMode, Effect, SIZES, Terrain};

use super::{FULL_UV, theme};
use crate::app::App;
use crate::document::Command;

/// How far apart a stroke's dabs are, as a fraction of the brush radius.
const DAB_SPACING: f32 = 0.25;

const GENERATE: [Effect; 4] = [
    Effect::Fractal,
    Effect::Ridges,
    Effect::Mounds,
    Effect::Spikes,
];
const SHAPE: [Effect; 9] = [
    Effect::Erode,
    Effect::Smooth,
    Effect::Sharpen,
    Effect::Raise,
    Effect::Lower,
    Effect::Invert,
    Effect::Equalize,
    Effect::Terrace,
    Effect::Noise,
];
const EDGES: [Effect; 4] = [
    Effect::SlopeNoise,
    Effect::SoftEdges,
    Effect::RoundEdges,
    Effect::SquareEdges,
];

/// The open editor's settings.
pub struct TerrainEditor {
    pub object: ObjectId,
    brush: Brush,
    /// How strongly a click on an effect applies it.
    strength: f32,
    seed: u64,
    /// Where the stroke being painted last dabbed.
    stroke: Option<[f32; 2]>,
    /// The object's heights and their picture, for the mesh with this id.
    shown: Option<(u64, Arc<Terrain>, egui::TextureHandle)>,
}

impl TerrainEditor {
    pub fn new(object: ObjectId) -> Self {
        Self {
            object,
            brush: Brush::default(),
            strength: 0.5,
            seed: object.0,
            stroke: None,
            shown: None,
        }
    }
}

/// The terrain an object is, if it's one.
pub fn terrain_of(o: &Object) -> Option<Arc<Terrain>> {
    match &o.source {
        Source::Terrain(t) => Some(t.clone()),
        Source::Plane(_) | Source::Primitive(_) => None,
        Source::Library(_) | Source::Embedded => Terrain::from_mesh(&o.mesh).map(Arc::new),
    }
}

/// Whether to offer the editor for `o`.
pub fn is_terrain(o: &Object) -> bool {
    match &o.source {
        Source::Terrain(_) => true,
        Source::Plane(_) | Source::Primitive(_) => false,
        Source::Library(_) | Source::Embedded => Terrain::is_grid(&o.mesh),
    }
}

/// The height map as a picture: black low, white high, clipped ground tinted.
fn picture(t: &Terrain) -> ColorImage {
    let pixels = t
        .heights
        .iter()
        .map(|&h| {
            let v = (h >> 8) as u8;
            if h < t.clip[0] || h > t.clip[1] {
                theme::TERRAIN_CLIPPED.lerp_to_gamma(Color32::from_gray(v), 0.4)
            } else {
                Color32::from_gray(v)
            }
        })
        .collect();
    ColorImage::new([t.size, t.size], pixels)
}

/// The dab positions from `from` towards `to`, `step` apart, ending at `to`.
fn dabs(from: [f32; 2], to: [f32; 2], step: f32) -> Vec<[f32; 2]> {
    let d = [to[0] - from[0], to[1] - from[1]];
    let count = (d[0].hypot(d[1]) / step.max(1e-4)).ceil().max(1.0) as usize;
    (1..=count)
        .map(|i| {
            let k = i as f32 / count as f32;
            [from[0] + d[0] * k, from[1] + d[1] * k]
        })
        .collect()
}

impl App {
    pub(crate) fn terrain_window(&mut self, ctx: &egui::Context) {
        let Some(mut editor) = self.ui_state.terrain.take() else {
            return;
        };
        // Gone with its object (deleted, undone, or another document).
        let Some(o) = self.doc.scene.get(editor.object) else {
            return;
        };
        let (mesh, locked) = (o.mesh.id, o.locked);
        if editor.shown.as_ref().is_none_or(|s| s.0 != mesh) {
            let Some(t) = terrain_of(o) else {
                return;
            };
            let filter = TextureOptions::NEAREST;
            let texture = ctx.load_texture("terrain", picture(&t), filter);
            editor.shown = Some((mesh, t, texture));
        }
        let Some((_, terrain, texture)) = editor.shown.clone() else {
            return;
        };
        let title = format!("Terrain editor: {}", o.name);
        let mut open = true;
        let mut edited: Option<Terrain> = None;
        egui::Window::new(title)
            .id(egui::Id::unique("terrain editor"))
            .open(&mut open)
            .resizable(false)
            .default_pos(theme::TERRAIN_EDITOR_AT)
            .show(ctx, |ui| {
                ui.add_enabled_ui(!locked, |ui| {
                    ui.horizontal_top(|ui| {
                        ui.vertical(|ui| {
                            canvas(ui, &mut editor, &terrain, &texture, &mut edited);
                        });
                        ui.vertical(|ui| {
                            ui.set_width(theme::TERRAIN_TOOLS_WIDTH);
                            self.terrain_tools(ui, &mut editor, &terrain, &mut edited);
                        });
                    });
                });
                if locked {
                    ui.weak("This layer is locked.");
                }
            });
        if let Some(t) = edited
            && t != *terrain
            && let Some(o) = self.doc.scene.get_mut(editor.object)
        {
            o.set_terrain(Arc::new(t));
        }
        if open {
            self.ui_state.terrain = Some(editor);
        }
    }

    fn terrain_tools(
        &mut self,
        ui: &mut egui::Ui,
        editor: &mut TerrainEditor,
        terrain: &Terrain,
        edited: &mut Option<Terrain>,
    ) {
        ui.horizontal(|ui| {
            if ui.button("New").on_hover_text("Flatten").clicked() {
                *edited = Some(Terrain {
                    lattice: terrain.lattice,
                    ..Terrain::flat(terrain.size)
                });
            }
            if ui
                .button("Picture…")
                .on_hover_text("Take the heights from a picture")
                .clicked()
            {
                self.command(Command::PickHeights(editor.object));
            }
            if ui
                .add_enabled(self.doc.history.can_undo(), egui::Button::new("Undo"))
                .clicked()
            {
                self.doc.history.undo(&mut self.doc.scene);
            }
        });
        ui.add_space(theme::SPACE_S);
        ui.add(egui::Slider::new(&mut editor.strength, 0.05..=1.0).text("Strength"));
        for (title, effects) in [
            ("Generate", &GENERATE[..]),
            ("Shape", &SHAPE[..]),
            ("Edges and slopes", &EDGES[..]),
        ] {
            ui.add_space(theme::SPACE_S);
            ui.strong(title);
            ui.horizontal_wrapped(|ui| {
                for &e in effects {
                    if ui.button(e.name()).on_hover_text(e.hint()).clicked() {
                        editor.seed = editor.seed.wrapping_add(1);
                        let (strength, seed) = (editor.strength, editor.seed);
                        self.reshape_terrain(
                            ui.ctx(),
                            editor.object,
                            e.name(),
                            terrain.clone(),
                            move |t| t.apply(e, strength, seed),
                        );
                    }
                }
            });
        }
        ui.add_space(theme::SPACE_M);
        let mut size = terrain.size;
        egui::ComboBox::from_label("Resolution")
            .selected_text(format!("{size} × {size}"))
            .show_ui(ui, |ui| {
                for n in SIZES {
                    ui.selectable_value(&mut size, n, format!("{n} × {n}"));
                }
            });
        if size != terrain.size {
            self.reshape_terrain(
                ui.ctx(),
                editor.object,
                "Changing resolution",
                terrain.clone(),
                move |t| t.resize(size),
            );
        }
        let percent = |v: u16| f32::from(v) / f32::from(u16::MAX) * 100.0;
        let (mut low, mut high) = (percent(terrain.clip[0]), percent(terrain.clip[1]));
        let slider = |v, text| {
            egui::Slider::new(v, 0.0..=100.0)
                .fixed_decimals(0)
                .suffix("%")
                .text(text)
        };
        let mut moved = ui.add(slider(&mut low, "Cut below")).changed();
        moved |= ui.add(slider(&mut high, "Cut above")).changed();
        if moved {
            let raw = |v: f32| (v / 100.0 * f32::from(u16::MAX)).round() as u16;
            let mut t = terrain.clone();
            t.clip = [raw(low.min(high)), raw(high.max(low))];
            *edited = Some(t);
        }
    }
}

/// The height map, painted on by dragging, with the brush's settings under it.
fn canvas(
    ui: &mut egui::Ui,
    editor: &mut TerrainEditor,
    terrain: &Terrain,
    texture: &egui::TextureHandle,
    edited: &mut Option<Terrain>,
) {
    let side = theme::TERRAIN_CANVAS;
    let (rect, response) = ui.allocate_exact_size(vec2(side, side), Sense::click_and_drag());
    ui.painter()
        .image(texture.id(), rect, FULL_UV, Color32::WHITE);
    let at = |p: egui::Pos2| {
        let v = (p - rect.min) / side;
        [v.x, v.y]
    };
    let pointer = response.interact_pointer_pos().or(response.hover_pos());
    if let Some(p) = pointer {
        ui.painter().with_clip_rect(rect).circle_stroke(
            p,
            editor.brush.radius * side,
            Stroke::new(1.0, theme::ACCENT),
        );
    }
    let held = |b| response.is_pointer_button_down_on() && ui.input(|i| i.pointer.button_down(b));
    if held(egui::PointerButton::Secondary) {
        // Pick the height under the pointer.
        if let Some([x, y]) = pointer.map(at) {
            let n = terrain.size;
            let k = |v: f32| (v.clamp(0.0, 1.0) * (n - 1) as f32).round() as usize;
            editor.brush.level = f32::from(terrain.heights[k(y) * n + k(x)]) / f32::from(u16::MAX);
        }
    }
    match pointer
        .map(at)
        .filter(|_| held(egui::PointerButton::Primary))
    {
        Some(to) => {
            let step = editor.brush.radius * DAB_SPACING;
            let points = match editor.stroke {
                Some(from) if from != to => dabs(from, to, step),
                // Holding still keeps building up, except where it would only repeat.
                Some(_) if editor.brush.mode == BrushMode::Paint => Vec::new(),
                _ => vec![to],
            };
            if !points.is_empty() {
                let mut t = terrain.clone();
                for p in points {
                    t.paint(&editor.brush, p);
                }
                *edited = Some(t);
            }
            editor.stroke = Some(to);
            ui.ctx().request_repaint();
        }
        None => editor.stroke = None,
    }
    ui.add_space(theme::SPACE_S);
    let brush = &mut editor.brush;
    ui.horizontal(|ui| {
        for (mode, name) in [
            (BrushMode::Raise, "Raise"),
            (BrushMode::Lower, "Lower"),
            (BrushMode::Paint, "Paint height"),
            (BrushMode::Smooth, "Smooth"),
        ] {
            ui.selectable_value(&mut brush.mode, mode, name);
        }
    });
    ui.add(egui::Slider::new(&mut brush.radius, 0.01..=0.4).text("Size"));
    ui.add(egui::Slider::new(&mut brush.hardness, 0.0..=1.0).text("Hardness"));
    ui.add(egui::Slider::new(&mut brush.flow, 0.02..=1.0).text("Flow"));
    ui.add_enabled(
        brush.mode == BrushMode::Paint,
        egui::Slider::new(&mut brush.level, 0.0..=1.0).text("Height"),
    )
    .on_hover_text("Right-click the map to pick a height");
}

#[cfg(test)]
mod tests {
    use super::*;
    use vybe_core::mesh::Primitive;

    #[test]
    fn strokes_are_filled_in_between_frames() {
        let d = dabs([0.0, 0.0], [1.0, 0.0], 0.25);
        assert_eq!(d.len(), 4);
        assert_eq!(d.last(), Some(&[1.0, 0.0]));
        assert_eq!(dabs([0.5, 0.5], [0.5, 0.5], 0.0), [[0.5, 0.5]]);
    }

    #[test]
    fn only_terrains_are_offered_the_editor() {
        let t = Terrain::random(16, 1);
        let mut o = Object::new("hill", t.mesh(), 1.0);
        o.source = Source::Embedded;
        assert!(is_terrain(&o));
        assert_eq!(terrain_of(&o).unwrap().heights, t.heights);
        o.source = Source::Primitive(Primitive::Cube);
        o.mesh = Primitive::Cube.mesh();
        assert!(!is_terrain(&o) && terrain_of(&o).is_none());
    }

    #[test]
    fn the_picture_shows_heights_and_marks_what_is_clipped() {
        let mut t = Terrain::flat(2);
        t.heights = vec![0, u16::MAX, u16::MAX / 2, 0];
        let p = picture(&t);
        assert_eq!(p.pixels()[0], Color32::BLACK);
        assert_eq!(p.pixels()[1], Color32::WHITE);
        t.clip = [1, u16::MAX];
        assert_ne!(picture(&t).pixels()[0], Color32::BLACK);
    }
}
