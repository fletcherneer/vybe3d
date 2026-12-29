//! The texture editor: the noise, filters and colours behind one of the selected object's
//! procedural textures, with a flat preview. Changes make the object's own copy of the
//! texture (saved in the project); the library's is left as it is.

use eframe::egui::{self, TextureOptions, vec2};
use vybe_formats::texture::{
    ColorMap, Combination, Component, Filter, Noise, OUT_ALPHA, OUT_BUMP, OUT_COLOR, Texture,
};
use vybe_materials::{Env, Tables, TextureEval};

use super::{section, theme};
use crate::app::App;
use crate::render::find_texture;
use crate::task::{Status, Task};

/// How much of texture space the flat preview spans (as in Bryce's own swatches).
const PREVIEW_SPAN: f64 = 0.2;
/// A texture has at most this many components.
const MAX_COMPONENTS: usize = 3;

/// The kinds of noise, modes, filters, colour maps and blends that vybe3d reproduces. Other
/// values a texture already holds are kept, and shown as approximated.
const KERNELS: &[(u32, &str)] = &[
    (6, "Smooth random"),
    (5, "Linear random"),
    (9, "Fractal"),
    (10, "Turbulence"),
    (11, "Spots"),
    (17, "Waves"),
    (1, "Sine"),
    (19, "Linear sine"),
    (0, "None"),
];
const MODES: &[(u32, &str)] = &[
    (0, "Standard"),
    (1, "Irregular"),
    (2, "More irregular"),
    (3, "Maximum"),
    (4, "Multifractal"),
    (5, "Rotated"),
    (6, "Minimum"),
    (7, "Multiply"),
    (8, "Difference"),
    (9, "Mirrored"),
];
const DIMENSIONS: &[(u32, &str)] = &[(0, "1D"), (1, "2D"), (2, "3D")];
const FILTERS: &[(u32, &str)] = &[
    (0, "None"),
    (1, "Steps"),
    (2, "Saw"),
    (3, "Sine"),
    (4, "Fold"),
    (5, "Power"),
    (6, "Bell"),
    (7, "Clip"),
    (12, "Smooth clip"),
    (8, "Altitude and slope"),
    (9, "Slope"),
    (10, "Altitude"),
    (11, "Orientation"),
    (13, "Snow puddles"),
];
const COLOUR_MAPS: &[(u32, &str)] = &[
    (0, "One colour"),
    (5, "Two colours"),
    (6, "Three colours"),
    (4, "Three colours, smooth"),
    (1, "Red from value"),
    (2, "Green from value"),
    (3, "Blue from value"),
];
const BLENDS: &[(u32, &str)] = &[
    (2, "Average"),
    (3, "Multiply"),
    (4, "Larger"),
    (5, "Smaller"),
    (6, "Add"),
    (7, "Subtract"),
    (17, "Overlay"),
    (18, "Difference"),
    (8, "Mix by first"),
    (9, "Mix by second"),
    (10, "Mix by slope"),
    (11, "Mix by altitude"),
    (12, "Mix by orientation"),
    (1, "Colour over"),
    (0, "Keep first"),
];
const MAPPINGS: &[(u32, &str)] = &[
    (0, "Object space"),
    (1, "World space"),
    (2, "Parametric"),
    (3, "Parametric, scaled"),
    (4, "World top"),
    (5, "Spherical"),
    (6, "Cylindrical"),
    (7, "Reflection map"),
    (8, "Random"),
    (9, "Object top"),
    (10, "Object front"),
];

/// The open texture editor.
pub struct TextureEditor {
    /// The texture's resource id on the selected object.
    id: u32,
    component: usize,
    shown: Option<Texture>,
    task: Option<Task<egui::ColorImage>>,
    preview: Option<egui::TextureHandle>,
}

impl TextureEditor {
    pub fn new(id: u32) -> Self {
        Self {
            id,
            component: 0,
            shown: None,
            task: None,
            preview: None,
        }
    }

    /// Takes in a finished preview and starts the next if the texture has moved on.
    fn update_preview(&mut self, ctx: &egui::Context, t: &Texture, tables: std::sync::Arc<Tables>) {
        if let Some(task) = &mut self.task {
            match task.poll() {
                Status::Running => return,
                Status::Sent(image) => {
                    let filter = TextureOptions::LINEAR;
                    self.preview = Some(ctx.load_texture("texture preview", image, filter));
                }
                Status::Ended => {}
            }
            self.task = None;
        }
        if self.shown.as_ref() == Some(t) {
            return;
        }
        self.shown = Some(t.clone());
        let t = t.clone();
        self.task = Some(Task::run(ctx, move || {
            flat(&t, &tables, theme::TEXTURE_PREVIEW_PIXELS)
        }));
    }
}

/// The texture seen flat, `side` pixels square: its colours, or its values in grey when it
/// has no colour.
fn flat(t: &Texture, tables: &Tables, side: usize) -> egui::ColorImage {
    let eval = TextureEval::new(t);
    let n = side as f64;
    let mut rgb = Vec::with_capacity(side * side * 3);
    for row in 0..side {
        for column in 0..side {
            let (across, up) = (column as f64 / n, 1.0 - row as f64 / n);
            let env = Env {
                altitude: up,
                slope: across,
                orientation: 0.0,
                ..Default::default()
            };
            let p = [PREVIEW_SPAN * across, PREVIEW_SPAN * up, 0.0];
            let s = eval.sample(tables, p, &env);
            if t.outputs & OUT_COLOR != 0 {
                rgb.extend(s.color);
            } else {
                rgb.extend([(s.value.clamp(0.0, 1.0) * 255.0) as u8; 3]);
            }
        }
    }
    egui::ColorImage::from_rgb([side; 2], &rgb)
}

impl App {
    pub(crate) fn texture_window(&mut self, ctx: &egui::Context) {
        let Some(mut editor) = self.ui_state.texture_editor.take() else {
            return;
        };
        // Gone with its object, or when another is selected that lacks the texture.
        let Some(o) = self.doc.scene.selected_object() else {
            return;
        };
        let (object, locked) = (o.id, o.locked);
        let id = editor.id;
        let library = find_texture(&self.library.materials, &o.material, id);
        let Some(texture) = library else {
            return;
        };
        let original = original(&self.library.materials, &o.material, id);
        let mut material = o.material.clone();
        editor.update_preview(ctx, &texture, self.library.textures.tables());

        let mut after = texture.clone();
        let mut revert = false;
        let mut open = true;
        egui::Window::new("Texture editor")
            .id(egui::Id::unique("texture editor"))
            .open(&mut open)
            .resizable(false)
            .default_pos(theme::TEXTURE_EDITOR_AT)
            .show(ctx, |ui| {
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| {
                        let side = vec2(theme::TEXTURE_PREVIEW, theme::TEXTURE_PREVIEW);
                        match &editor.preview {
                            Some(t) => {
                                ui.add(egui::Image::new(t).fit_to_exact_size(side));
                            }
                            None => {
                                ui.allocate_exact_size(side, egui::Sense::hover());
                            }
                        }
                        ui.weak("Flat view");
                        if original.as_ref().is_some_and(|o| *o != texture) {
                            revert = ui
                                .add_enabled(!locked, egui::Button::new("Revert"))
                                .on_hover_text("Back to the texture as it came")
                                .clicked();
                        }
                    });
                    ui.vertical(|ui| {
                        ui.set_width(theme::TEXTURE_EDITOR_WIDTH);
                        egui::ScrollArea::vertical()
                            .max_height(theme::TEXTURE_EDITOR_HEIGHT)
                            .min_scrolled_height(theme::TEXTURE_EDITOR_HEIGHT)
                            .show(ui, |ui| {
                                ui.add_enabled_ui(!locked, |ui| {
                                    controls(ui, &mut after, &mut editor.component);
                                });
                            });
                    });
                });
            });
        if revert && let Some(original) = original {
            material.edited.retain(|(i, _)| *i != id);
            // A texture with no other source (one of the user's own) keeps its copy.
            if find_texture(&self.library.materials, &material, id).as_ref() != Some(&original) {
                material.edit_texture(id, original);
            }
            self.doc.scene.restyle(object, &material);
        } else if !locked && after != texture {
            material.edit_texture(id, after);
            self.doc.scene.restyle(object, &material);
        }
        if open {
            self.ui_state.texture_editor = Some(editor);
        }
    }
}

/// The texture `id` as it was before any edit, if it came from somewhere.
fn original(
    materials: &[crate::library::MaterialLibrary],
    m: &vybe_core::material::ObjectMaterial,
    id: u32,
) -> Option<Texture> {
    let mut untouched = m.clone();
    untouched.edited.clear();
    find_texture(materials, &untouched, id)
}

/// A drop-down over `options`. A value that isn't among them is kept and shown as such.
fn choose(ui: &mut egui::Ui, id: &str, value: &mut u32, options: &[(u32, &str)]) {
    let name = options.iter().find(|(v, _)| v == value).map_or_else(
        || format!("Type {value} (approximated)"),
        |(_, n)| (*n).into(),
    );
    egui::ComboBox::from_id_salt(id)
        .width(theme::TEXTURE_CHOICE_WIDTH)
        .selected_text(name)
        .show_ui(ui, |ui| {
            for (v, n) in options {
                ui.selectable_value(value, *v, *n);
            }
        });
}

fn choose_row(ui: &mut egui::Ui, label: &str, id: &str, value: &mut u32, options: &[(u32, &str)]) {
    ui.label(label);
    choose(ui, id, value, options);
    ui.end_row();
}

fn noise_rows(ui: &mut egui::Ui, id: &str, n: &mut Noise) {
    let (mut kernel, mut mode, mut dims) = (n.kernel.into(), n.mode.into(), n.dims.into());
    choose_row(ui, "Noise", &format!("{id}-kernel"), &mut kernel, KERNELS);
    choose_row(ui, "Octaves", &format!("{id}-mode"), &mut mode, MODES);
    ui.label("Detail");
    ui.add(egui::Slider::new(&mut n.detail, 0..=9));
    ui.end_row();
    choose_row(
        ui,
        "Dimensions",
        &format!("{id}-dims"),
        &mut dims,
        DIMENSIONS,
    );
    let byte = |v: u32| u8::try_from(v).unwrap_or(u8::MAX);
    (n.kernel, n.mode, n.dims) = (byte(kernel), byte(mode), byte(dims));
}

fn numbers<const N: usize>(ui: &mut egui::Ui, label: &str, v: &mut [f32; N], speed: f64) {
    ui.label(label);
    ui.horizontal(|ui| {
        for x in v {
            ui.add(egui::DragValue::new(x).speed(speed));
        }
    });
    ui.end_row();
}

fn filter_rows(ui: &mut egui::Ui, id: &str, f: &mut Filter) {
    choose_row(ui, "Filter", id, &mut f.kind, FILTERS);
    if f.kind == 0 {
        return;
    }
    if f.kind == 1 || f.kind == 8 {
        ui.label("Count");
        ui.add(egui::DragValue::new(&mut f.n).range(0..=64));
        ui.end_row();
    }
    let mut ab = [f.a, f.b];
    numbers(ui, "Amounts", &mut ab, 0.02);
    [f.a, f.b] = ab;
}

fn map_rows(ui: &mut egui::Ui, id: &str, map: &mut ColorMap) {
    choose_row(ui, "Colouring", id, &mut map.mode, COLOUR_MAPS);
    let used = match map.mode {
        0..=3 => 1,
        5 => 2,
        _ => 3,
    };
    ui.label("Colours");
    ui.horizontal(|ui| {
        for c in &mut map.colors[..used] {
            ui.color_edit_button_srgb(c);
        }
    });
    ui.end_row();
}

/// The texture's produced outputs follow its components'.
fn refresh_outputs(t: &mut Texture) {
    t.outputs = t.components.iter().fold(0, |all, c| all | c.outputs);
}

/// A further component: a copy of the last, averaged in.
fn add_component(t: &mut Texture) {
    let Some(last) = t.components.last().copied() else {
        return;
    };
    if t.components.len() < MAX_COMPONENTS {
        /// Blend mode 2, merging colour, bump and value alike.
        const AVERAGE: Combination = Combination {
            mode: 2,
            color: 1,
            bump: 1,
            alpha: 1,
        };
        t.combine[t.components.len() - 1] = AVERAGE;
        t.components.push(last);
    }
}

fn remove_component(t: &mut Texture, i: usize) {
    if t.components.len() > 1 && i < t.components.len() {
        t.components.remove(i);
        if i < 2 {
            t.combine[0] = if i == 0 { t.combine[1] } else { t.combine[0] };
        }
        refresh_outputs(t);
    }
}

fn controls(ui: &mut egui::Ui, t: &mut Texture, selected: &mut usize) {
    *selected = (*selected).min(t.components.len().saturating_sub(1));
    ui.horizontal(|ui| {
        for i in 0..t.components.len() {
            let name = ["Layer 1", "Layer 2", "Layer 3"][i.min(2)];
            ui.selectable_value(selected, i, name);
        }
        if t.components.len() < MAX_COMPONENTS
            && ui.button("+").on_hover_text("Add a layer").clicked()
        {
            add_component(t);
            *selected = t.components.len() - 1;
        }
        if t.components.len() > 1 && ui.button("−").on_hover_text("Remove this layer").clicked() {
            remove_component(t, *selected);
            *selected = selected.saturating_sub(1);
        }
    });
    let i = *selected;
    if i > 0 {
        section(ui, "Blend with the layers above", |ui| {
            let c = &mut t.combine[i - 1];
            let before = c.mode;
            choose_row(ui, "Blend", "blend", &mut c.mode, BLENDS);
            // A newly chosen blend applies to colour, bump and value.
            if c.mode != before {
                (c.color, c.bump, c.alpha) = (1, 1, 1);
            }
        });
    }
    let mut outputs_changed = false;
    if let Some(c) = t.components.get_mut(i) {
        let before = *c;
        section(ui, "Pattern", |ui| {
            noise_rows(ui, "noise", &mut c.noise);
            numbers(ui, "Scale", &mut c.scales, 0.25);
            numbers(ui, "Rotation", &mut c.angles, 1.0);
        });
        section(ui, "Distortion", |ui| {
            ui.label("Amount");
            ui.add(egui::DragValue::new(&mut c.phase_amplitude).speed(0.25));
            ui.end_row();
            if c.phase_amplitude != 0.0 {
                noise_rows(ui, "phase", &mut c.phase);
                numbers(ui, "Scale", &mut c.phase_scales, 2.0);
                numbers(ui, "Rotation", &mut c.phase_angles, 1.0);
            }
        });
        section(ui, "Value and colour", |ui| {
            ui.label("Gives");
            ui.horizontal(|ui| {
                for (bit, label) in [
                    (OUT_COLOR, "Colour"),
                    (OUT_ALPHA, "Value"),
                    (OUT_BUMP, "Bump"),
                ] {
                    let mut on = c.outputs & bit != 0;
                    if ui.checkbox(&mut on, label).changed() {
                        c.outputs ^= bit;
                        outputs_changed = true;
                        if bit == OUT_BUMP && on {
                            c.bump_setting = c.bump_setting.max(1);
                        }
                    }
                }
            });
            ui.end_row();
            filter_rows(ui, "filter", &mut c.filter);
            if c.outputs & OUT_COLOR != 0 {
                map_rows(ui, "map", &mut c.map);
            }
        });
        // Bryce keeps angles and scales as whole numbers; the matrices follow them.
        c.scales = c.scales.map(f32::round);
        c.angles = c.angles.map(f32::round);
        c.phase_scales = c.phase_scales.map(f32::round);
        c.phase_angles = c.phase_angles.map(f32::round);
        c.phase_amplitude = c.phase_amplitude.round();
        if placement(c) != placement(&before) {
            c.rebuild_matrices();
        }
    }
    if outputs_changed {
        refresh_outputs(t);
    }
    section(ui, "Whole texture", |ui| {
        choose_row(ui, "Mapping", "mapping", &mut t.mapping, MAPPINGS);
        ui.label("Repeat");
        ui.horizontal(|ui| {
            for s in &mut t.scale {
                ui.add(egui::DragValue::new(s).speed(0.005).range(0.0..=100.0));
            }
        });
        ui.end_row();
    });
}

/// What the noise matrices are made from.
fn placement(c: &Component) -> ([f32; 3], [f32; 2], [f32; 3], [f32; 2]) {
    (c.scales, c.angles, c.phase_scales, c.phase_angles)
}

#[cfg(test)]
mod tests {
    use super::*;
    use vybe_core::material::new_texture;

    #[test]
    fn layers_are_added_and_removed_within_limits() {
        let mut t = new_texture();
        for _ in 0..5 {
            add_component(&mut t);
        }
        assert_eq!(t.components.len(), MAX_COMPONENTS);
        for _ in 0..5 {
            remove_component(&mut t, 0);
        }
        assert_eq!(t.components.len(), 1);
        assert!(t.is_valid());
    }

    #[test]
    fn the_flat_view_shows_colour_and_follows_changes() {
        let tables = Tables::fallback();
        let t = new_texture();
        let a = flat(&t, &tables, 32);
        assert_eq!(a.pixels().len(), 32 * 32);
        assert!(a.pixels().iter().any(|p| *p != a.pixels()[0]), "a pattern");
        let mut other = t.clone();
        other.components[0].map.colors = [[255, 0, 0], [255, 0, 0], [0; 3]];
        let b = flat(&other, &tables, 32);
        assert!(b.pixels().iter().all(|p| p.r() == 255 && p.g() == 0));
        // Without colour, its values show in grey.
        other.outputs = OUT_ALPHA;
        let grey = flat(&other, &tables, 8);
        assert!(grey.pixels().iter().all(|p| p.r() == p.b()));
    }

    #[test]
    fn showing_the_controls_changes_nothing() {
        let mut t = new_texture();
        add_component(&mut t);
        t.components[1].noise.kernel = 14; // Not one of the listed kinds.
        t.components[1].phase_amplitude = 3.0;
        let before = t.clone();
        let ctx = egui::Context::default();
        for i in 0..2 {
            let mut selected = i;
            for _ in 0..3 {
                let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                    controls(ui, &mut t, &mut selected)
                });
                out.textures_delta.clear();
            }
        }
        assert_eq!(t, before);
    }
}
