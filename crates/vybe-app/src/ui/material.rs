//! The Material Lab: every channel of the selected object's material, with a ray traced
//! preview on Bryce's sample sphere. It follows the selection. Changes apply to the parts of
//! a model that had the same material, and are saved in the project.

use eframe::egui::{self, TextureOptions, vec2};
use glam::Vec3;
use vybe_core::material::{Channel, ObjectMaterial};
use vybe_formats::material::{Material, TextureRef};
use vybe_formats::texture::Texture;
use vybe_render::Settings;
use vybe_render::preview;
use vybe_render::surface::{FLAG_ADDITIVE, FLAG_FUZZY, FLAG_GLOW, FLAG_NO_REFRACTION};
use vybe_render::volume::{FLAG_BEAMS, FLAG_SOLID, FLAG_VOLUME, MARCHED};

use super::texture::TextureEditor;
use super::{color_edit, section, theme};
use crate::app::App;
use crate::render::find_texture;
use crate::task::{Status, Task};

/// Where the preview's sun is (x right, y up, z towards you): more to the front than in
/// Bryce's preset pictures, so dark and textured materials can still be seen.
const PREVIEW_SUN: Vec3 = Vec3::new(-0.45, 0.6, 0.66);

/// The open Material Lab: its preview.
#[derive(Default)]
pub struct MaterialLab {
    /// The material the preview shows, or is being rendered to show.
    shown: Option<(Material, Vec<(u32, Texture)>)>,
    task: Option<Task<egui::ColorImage>>,
    texture: Option<egui::TextureHandle>,
}

impl App {
    pub(crate) fn material_window(&mut self, ctx: &egui::Context) {
        let Some(mut lab) = self.ui_state.material_lab.take() else {
            return;
        };
        let mut open = true;
        let selected = self.doc.scene.selected_object();
        let edit = selected.map(|o| (o.id, o.locked, o.material.material.clone()));
        let title = selected.map_or_else(
            || "Material Lab".into(),
            |o| {
                let name = o.group.as_ref().map_or(&o.name, |g| &g.name);
                format!("Material Lab: {name}")
            },
        );
        if edit.is_some() {
            self.update_preview(ctx, &mut lab);
        }
        let textures = self.texture_choices();
        let mut after = edit.as_ref().map(|e| e.2.clone());
        let (mut open_texture, mut new_texture) = (None, false);
        egui::Window::new(title)
            .id(egui::Id::unique("material lab"))
            .open(&mut open)
            .resizable(false)
            .default_pos(theme::MATERIAL_LAB_AT)
            .show(ctx, |ui| {
                let (Some((_, locked, _)), Some(m)) = (&edit, &mut after) else {
                    ui.weak("Select an object to edit its material.");
                    return;
                };
                ui.horizontal_top(|ui| {
                    ui.vertical(|ui| preview(ui, &lab));
                    ui.vertical(|ui| {
                        ui.set_width(theme::MATERIAL_LAB_WIDTH);
                        egui::ScrollArea::vertical()
                            .max_height(theme::MATERIAL_LAB_HEIGHT)
                            .min_scrolled_height(theme::MATERIAL_LAB_HEIGHT)
                            .show(ui, |ui| {
                                ui.add_enabled_ui(!locked, |ui| {
                                    (open_texture, new_texture) = texture_list(ui, &textures);
                                    controls(ui, m, &textures);
                                });
                            });
                    });
                });
                if *locked {
                    ui.weak("This layer is locked.");
                }
            });
        if let (Some((id, false, before)), Some(mut after)) = (edit, after)
            && let Some(o) = self.doc.scene.get(id)
        {
            let mut material = o.material.clone();
            if new_texture {
                let texture = TextureRef::Procedural(material.add_texture());
                // On the colours to begin with, so it's seen.
                Channel::Diffuse.set_texture(&mut after, Some(texture));
                Channel::Ambient.set_texture(&mut after, Some(texture));
                open_texture = Some(texture.id());
            }
            if new_texture || before != after {
                material.material = after;
                self.doc.scene.restyle(id, &material);
            }
            if let Some(texture) = open_texture {
                self.ui_state.texture_editor = Some(TextureEditor::new(texture));
            }
        }
        if open {
            self.ui_state.material_lab = Some(lab);
        }
    }

    /// Takes in a finished preview, and starts the next if the material has moved on. One at
    /// a time, so dragging a slider doesn't pile up renders.
    fn update_preview(&self, ctx: &egui::Context, lab: &mut MaterialLab) {
        if let Some(task) = &mut lab.task {
            match task.poll() {
                Status::Running => return,
                Status::Sent(image) => {
                    lab.texture =
                        Some(ctx.load_texture("material preview", image, TextureOptions::LINEAR));
                }
                Status::Ended => {}
            }
            lab.task = None;
        }
        let Some(o) = self.doc.scene.selected_object() else {
            return;
        };
        let (m, edited) = (&o.material.material, &o.material.edited);
        if lab
            .shown
            .as_ref()
            .is_some_and(|s| &s.0 == m && &s.1 == edited)
        {
            return;
        }
        lab.shown = Some((m.clone(), edited.clone()));
        lab.task = Some(render_preview(
            ctx,
            &o.material,
            &|m, id| find_texture(&self.library.materials, m, id),
            self.library.textures.tables(),
        ));
    }

    /// The textures the selected material can use: its own, and its preset's (so one that was
    /// switched off can be picked again).
    fn texture_choices(&self) -> Vec<(TextureRef, String)> {
        let Some(o) = self.doc.scene.selected_object() else {
            return Vec::new();
        };
        let preset = o
            .material
            .preset
            .as_ref()
            .and_then(|p| self.library.find_material(p))
            .map(|(l, i)| &self.library.materials[l].presets[i]);
        let made = o
            .material
            .edited
            .iter()
            .map(|(id, _)| TextureRef::Procedural(*id));
        let refs = o
            .material
            .material
            .textures()
            .chain(preset.into_iter().flat_map(|p| p.material.textures()))
            .chain(made);
        choices(refs, |t| match t {
            TextureRef::Procedural(id) => {
                find_texture(&self.library.materials, &o.material, id).map(|t| t.name)
            }
            TextureRef::Picture(id) => o.material.picture(id).map(|p| p.texture.name.clone()),
            TextureRef::Unknown { .. } => None,
        })
    }
}

/// The material's procedural textures, to open in the texture editor, and a button for a new
/// one. Returns the one to open, and whether to make one.
fn texture_list(ui: &mut egui::Ui, textures: &[(TextureRef, String)]) -> (Option<u32>, bool) {
    let (mut open, mut new) = (None, false);
    section(ui, "Textures", |ui| {
        for (t, name) in textures {
            if let TextureRef::Procedural(id) = *t {
                ui.label(name);
                if ui.button("Edit…").clicked() {
                    open = Some(id);
                }
                ui.end_row();
            }
        }
        ui.label("");
        new = ui
            .button("New texture")
            .on_hover_text("Make your own noise texture")
            .clicked();
        ui.end_row();
    });
    (open, new)
}

/// Each usable texture once, with a name to show: its own if it has a real one, else its
/// number. Textures that can't be found are left out.
fn choices(
    refs: impl Iterator<Item = TextureRef>,
    name: impl Fn(TextureRef) -> Option<String>,
) -> Vec<(TextureRef, String)> {
    let mut out: Vec<(TextureRef, String)> = Vec::new();
    for t in refs {
        if out.iter().any(|(u, _)| *u == t) {
            continue;
        }
        let Some(n) = name(t) else {
            continue;
        };
        let label = match vybe_core::names::meaningful(&n) {
            Some(n) => n.to_string(),
            None => format!("Texture {}", out.len() + 1),
        };
        out.push((t, label));
    }
    out
}

fn render_preview(
    ctx: &egui::Context,
    material: &ObjectMaterial,
    texture: vybe_render::scene::TextureLookup,
    tables: std::sync::Arc<vybe_materials::Tables>,
) -> Task<egui::ColorImage> {
    let (mut scene, camera) = preview::build(material, texture, tables);
    scene.lighting.sun_dir = preview::from_view(PREVIEW_SUN).normalize();
    let side = theme::MATERIAL_PREVIEW_PIXELS;
    Task::run(ctx, move || {
        let image = vybe_render::render(&scene, &camera, (side, side), &Settings::default());
        egui::ColorImage::from_rgb([side as usize; 2], &image.rgb)
    })
}

fn preview(ui: &mut egui::Ui, lab: &MaterialLab) {
    let size = vec2(theme::MATERIAL_PREVIEW, theme::MATERIAL_PREVIEW);
    match &lab.texture {
        Some(t) => {
            ui.add(egui::Image::new(t).fit_to_exact_size(size));
        }
        None => {
            ui.allocate_exact_size(size, egui::Sense::hover());
        }
    }
    if lab.task.is_some() {
        ui.horizontal(|ui| {
            ui.spinner();
            ui.weak("Updating preview…");
        });
    }
}

/// "Own" or one of the textures, for a channel. Returns true while the channel uses its own
/// setting, so that's what should be shown beside it.
fn source(
    ui: &mut egui::Ui,
    m: &mut Material,
    channel: Channel,
    textures: &[(TextureRef, String)],
) -> bool {
    let (source, slots) = channel.get(m);
    let current = slots[0].filter(|_| source.is_textured());
    if textures.is_empty() && !source.is_textured() {
        return true;
    }
    let shown = match current {
        None => "Own",
        // A blend of several textures: kept until something else is picked.
        Some(_) if !matches!(source, vybe_formats::material::Source::Column(_)) => "Blend",
        Some(t) => textures
            .iter()
            .find(|(u, _)| *u == t)
            .map_or("Texture", |(_, n)| n),
    };
    let mut pick = None;
    egui::ComboBox::from_id_salt(channel)
        .width(theme::MATERIAL_SOURCE_WIDTH)
        .selected_text(shown)
        .truncate()
        .show_ui(ui, |ui| {
            if ui.selectable_label(current.is_none(), "Own").clicked() {
                pick = Some(None);
            }
            for (t, name) in textures {
                if ui.selectable_label(current == Some(*t), name).clicked() {
                    pick = Some(Some(*t));
                }
            }
        });
    if let Some(p) = pick {
        channel.set_texture(m, p);
    }
    !channel.get(m).0.is_textured()
}

fn controls(ui: &mut egui::Ui, m: &mut Material, textures: &[(TextureRef, String)]) {
    section(ui, "Colours", |ui| {
        for (channel, label) in [
            (Channel::Diffuse, "Diffuse"),
            (Channel::Ambient, "Ambient"),
            (Channel::Specular, "Specular"),
            (Channel::Halo, "Halo"),
            (Channel::Transparent, "Transparent"),
        ] {
            ui.label(label);
            ui.horizontal(|ui| {
                if source(ui, m, channel, textures) {
                    let c = match channel {
                        Channel::Diffuse => &mut m.diffuse_color,
                        Channel::Ambient => &mut m.ambient_color,
                        Channel::Specular => &mut m.specular_color,
                        Channel::Halo => &mut m.halo_color,
                        _ => &mut m.transparent_color,
                    };
                    color_edit(ui, &mut c.color.0);
                }
            });
            ui.end_row();
        }
        if tints_inside(m) {
            let hint = "Colours what's seen through the object, and its shadow";
            ui.label("Inside").on_hover_text(hint);
            color_edit(ui, &mut m.volume_color.0);
            ui.end_row();
        }
    });
    section(ui, "Surface", |ui| {
        for (channel, label) in [
            (Channel::Diffusion, "Diffusion"),
            (Channel::Ambience, "Ambience"),
            (Channel::Specularity, "Specularity"),
            (Channel::Metallicity, "Metallicity"),
            (Channel::Reflection, "Reflection"),
            (Channel::Transparency, "Transparency"),
            (Channel::Bump, "Bump height"),
        ] {
            ui.label(label);
            ui.horizontal(|ui| {
                let own = source(ui, m, channel, textures);
                let (v, range) = match channel {
                    Channel::Diffusion => (&mut m.diffusion, 0.0..=1.0),
                    Channel::Ambience => (&mut m.ambience, 0.0..=1.0),
                    Channel::Specularity => (&mut m.specularity, 0.0..=1.0),
                    Channel::Metallicity => (&mut m.metallicity, 0.0..=1.0),
                    Channel::Reflection => (&mut m.reflection, 0.0..=1.0),
                    Channel::Transparency => (&mut m.transparency, 0.0..=1.0),
                    _ => (&mut m.bump, -1.0..=1.0),
                };
                // Bryce still weighs these by their value when a texture drives them.
                let weighs = matches!(
                    channel,
                    Channel::Reflection | Channel::Transparency | Channel::Bump
                );
                if own || weighs {
                    ui.add(egui::Slider::new(&mut v.value, range));
                }
            });
            ui.end_row();
        }
        ui.label("Refraction");
        ui.add(egui::Slider::new(&mut m.refraction, 0.0..=2.55));
        ui.end_row();
    });
    section(ui, "Options", |ui| {
        for (bit, label, hint) in [
            (
                FLAG_NO_REFRACTION,
                "Light passes straight through",
                "No bending as light crosses the surface",
            ),
            (FLAG_GLOW, "Flat glow", "Lit by itself, without shading"),
            (
                FLAG_FUZZY,
                "Fuzzy",
                "Soft at the edges of a solid object; the clearer it is, the less its surface shows",
            ),
            (
                FLAG_ADDITIVE,
                "Additive",
                "Adds its light to what's behind it",
            ),
            (
                FLAG_VOLUME,
                "Volume",
                "A cloud, fire or smoke filling the object",
            ),
            (
                FLAG_SOLID,
                "Solid volume",
                "A shape cut from the density texture inside the object, lit like a surface",
            ),
            (
                FLAG_BEAMS,
                "Light beams",
                "Shows the beams of the sun and visible lamps inside the object",
            ),
        ] {
            ui.label("");
            flag(ui, &mut m.flags, bit, label).on_hover_text(hint);
            ui.end_row();
        }
    });
    if m.flags & MARCHED != 0 {
        section(ui, "Volume", |ui| {
            ui.label("Colour");
            color_edit(ui, &mut m.volume_color.0);
            ui.end_row();
            ui.label("Density");
            ui.horizontal(|ui| {
                if source(ui, m, Channel::VolumeDensity, textures) {
                    ui.add(egui::Slider::new(&mut m.volume_density.value, 0.0..=1.0));
                }
            });
            ui.end_row();
            for (label, v) in [
                ("Edge", &mut m.volume_edge),
                ("Sharpness", &mut m.volume_sharpness),
                ("Quality", &mut m.volume_quality),
            ] {
                ui.label(label);
                ui.add(egui::Slider::new(v, 0.0..=3.0));
                ui.end_row();
            }
        });
    }
}

/// Whether the volume colour shows on a material with a surface: light has to get inside, and
/// not by a route that skips the tint. (Volume materials have it among their own settings.)
fn tints_inside(m: &Material) -> bool {
    let clear = m.transparency.value > 0.0
        || m.transparency.source.is_textured()
        || m.flags & FLAG_GLOW != 0;
    clear && m.flags & (MARCHED | FLAG_NO_REFRACTION | FLAG_FUZZY) == 0
}

/// A checkbox for one bit of the material's flags.
fn flag(ui: &mut egui::Ui, flags: &mut u32, bit: u32, label: &str) -> egui::Response {
    let mut on = *flags & bit != 0;
    let r = ui.checkbox(&mut on, label);
    if r.changed() {
        *flags ^= bit;
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use vybe_formats::Rgb;

    #[test]
    fn texture_choices_are_listed_once_and_named() {
        let t = TextureRef::Procedural;
        let out = choices([t(1), t(2), t(1), t(3)].into_iter(), |r| match r.id() {
            1 => Some("Wood".into()),
            2 => Some("Untitled".into()),
            _ => None, // Not in any library.
        });
        let names: Vec<&str> = out.iter().map(|(_, n)| n.as_str()).collect();
        assert_eq!(names, ["Wood", "Texture 2"]);
    }

    #[test]
    fn the_preview_shows_the_material() {
        let ctx = egui::Context::default();
        let shot = |colour| {
            let m = ObjectMaterial::with_color(colour);
            let tables = std::sync::Arc::new(vybe_materials::Tables::fallback());
            let mut task = render_preview(&ctx, &m, &|_, _| None, tables);
            loop {
                match task.poll() {
                    Status::Sent(i) => return i,
                    Status::Ended => panic!("the preview failed"),
                    Status::Running => std::thread::sleep(std::time::Duration::from_millis(5)),
                }
            }
        };
        let (red, blue) = (shot([1.0, 0.0, 0.0]), shot([0.0, 0.0, 1.0]));
        let side = theme::MATERIAL_PREVIEW_PIXELS as usize;
        let middle = |i: &egui::ColorImage| i.pixels()[side / 2 * side + side / 2];
        assert!(middle(&red).r() > middle(&red).b());
        assert!(middle(&blue).b() > middle(&blue).r());
    }

    /// Every piece of text the controls draw for `m`.
    fn words(m: &mut Material) -> Vec<String> {
        fn collect(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_string()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| collect(s, out)),
                _ => {}
            }
        }
        let ctx = egui::Context::default();
        let mut found = Vec::new();
        // The first frames only measure.
        for _ in 0..3 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| controls(ui, m, &[]));
            out.textures_delta.clear();
            found.clear();
            out.shapes
                .iter()
                .for_each(|s| collect(&s.shape, &mut found));
        }
        found
    }

    #[test]
    fn the_inside_colour_is_offered_where_it_shows() {
        let offered = |flags: u32, transparency: f32| {
            let mut m = Material {
                flags,
                ..Default::default()
            };
            m.transparency.value = transparency;
            let before = m.clone();
            let shown = words(&mut m).iter().any(|w| w == "Inside");
            assert_eq!(m, before);
            shown
        };
        assert!(offered(0, 0.5));
        assert!(offered(FLAG_GLOW, 0.0));
        assert!(!offered(0, 0.0), "nothing gets in");
        for skips in [
            FLAG_NO_REFRACTION,
            FLAG_FUZZY,
            FLAG_VOLUME,
            FLAG_SOLID,
            FLAG_BEAMS,
        ] {
            assert!(!offered(skips, 0.5), "{skips:#x}");
        }
        let mut textured = Material::default();
        textured.transparency.source = vybe_formats::material::Source::Column(0);
        assert!(tints_inside(&textured));
    }

    #[test]
    fn controls_alone_change_nothing() {
        let mut m = Material::default();
        m.flags |= FLAG_VOLUME;
        m.diffuse_color.color = Rgb([0.3, 0.6, 0.9]);
        let before = m.clone();
        let ctx = egui::Context::default();
        let textures = [(TextureRef::Procedural(1), "Wood".to_string())];
        for _ in 0..3 {
            let mut out = ctx.run_ui(egui::RawInput::default(), |ui| {
                controls(ui, &mut m, &textures)
            });
            out.textures_delta.clear();
        }
        assert_eq!(m, before);
    }
}
