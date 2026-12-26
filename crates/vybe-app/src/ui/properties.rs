//! The Properties panel: the selected object's placement and material, or the sky's settings.

use eframe::egui::{self, Sense, vec2};

use super::*;
use crate::app::Library;
use crate::document::Command;
use vybe_core::material::{ObjectMaterial, PICTURE_FLAT, PICTURE_REPEATS_PER_SCALE, PICTURE_WRAP};
use vybe_formats::material::Source;

impl App {
    pub(crate) fn properties_panel(&mut self, ui: &mut egui::Ui) {
        header(ui, "Properties", |_| {});
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                padded(ui, |ui| {
                    if let Some(o) = self.doc.scene.selected_object() {
                        if o.group.is_some() {
                            self.group_editor(ui);
                        } else {
                            self.object_editor(ui);
                        }
                    } else if self.ui_state.sky_selected {
                        self.sky_editor(ui);
                    } else {
                        ui.add_space(theme::SPACE_M);
                        ui.weak("Select a layer to edit it: click it in the Layers panel or in the viewport.");
                        ui.add_space(theme::SPACE_M);
                        if ui.button("Edit the sky").clicked() {
                            self.ui_state.sky_selected = true;
                        }
                    }
                });
            });
    }

    fn object_editor(&mut self, ui: &mut egui::Ui) {
        let uniform = &mut self.ui_state.uniform_scale;
        let library = &self.library;
        let Some(o) = self.doc.scene.selected_object_mut() else {
            return;
        };
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            ui.painter()
                .rect_filled(r, theme::RADIUS, color32(o.material.base_color()));
            ui.add(egui::TextEdit::singleline(&mut o.name).desired_width(f32::INFINITY));
        });
        let plane = o.plane_kind();
        ui.horizontal(|ui| {
            ui.checkbox(&mut o.visible, "Visible");
            ui.checkbox(&mut o.locked, "Locked");
            if !o.is_infinite() {
                ui.checkbox(&mut o.cuts_ground, "Cuts the ground")
                    .on_hover_text("Renders as a hole in the ground; shown in the live view only while selected");
            }
            match plane {
                Some(_) => ui.weak("Infinite plane"),
                None => ui.weak(format!("{} triangles", o.mesh.triangle_count())),
            };
        });
        ui.add_space(theme::SPACE_S);
        let (mut ground, mut stand, mut pick, mut shape) = (false, false, false, false);
        let mut lab = false;
        let terrain = terrain::is_terrain(o);
        ui.add_enabled_ui(!o.locked, |ui| {
            if plane.is_some() {
                // A plane is level and endless: only its height can change.
                section(ui, "Transform", |ui| {
                    row(ui, "Height", |ui| {
                        ui.add(egui::DragValue::new(&mut o.position.y).speed(0.25))
                    });
                });
                pick |= picture_editor(ui, &mut o.material, true);
                lab |= material_editor(ui, library, &mut o.material);
                return;
            }
            if terrain {
                shape = ui
                    .button("Edit terrain…")
                    .on_hover_text("Paint and reshape its heights")
                    .clicked();
                ui.add_space(theme::SPACE_S);
            }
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
            pick |= picture_editor(ui, &mut o.material, false);
            lab |= material_editor(ui, library, &mut o.material);
            ui.add_space(theme::SPACE_S);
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
        if pick {
            self.command(Command::PickPicture);
        }
        if lab {
            self.ui_state.material_lab.get_or_insert_default();
        }
        if shape {
            self.edit_terrain();
        }
    }

    /// A whole model: it moves, turns and grows as one.
    fn group_editor(&mut self, ui: &mut egui::Ui) {
        let scene = &mut self.doc.scene;
        let Some(o) = scene.selected_object() else {
            return;
        };
        let (id, locked) = (o.id, o.locked);
        let Some(group) = &o.group else {
            return;
        };
        let (mut name, dial) = (group.name.clone(), &mut self.ui_state.group_turn);
        // How far this model has been turned since it was selected.
        if dial.0 != group.id {
            *dial = (group.id, 0.0);
        }
        let members = scene.members(id);
        let triangles: usize = members
            .iter()
            .filter_map(|&m| scene.get(m))
            .map(|o| o.mesh.triangle_count())
            .sum();
        if ui
            .add(egui::TextEdit::singleline(&mut name).desired_width(f32::INFINITY))
            .changed()
        {
            for &m in &members {
                if let Some(g) = scene.get_mut(m).and_then(|o| o.group.as_mut()) {
                    g.name = name.clone();
                }
            }
        }
        ui.weak(format!("{} parts, {triangles} triangles", members.len()));
        ui.add_space(theme::SPACE_S);
        let Some(pivot) = scene.pivot(id) else {
            return;
        };
        let (lo, hi) = scene.group_bounds(id).unwrap_or((pivot, pivot));
        let size = (hi - lo).max_element();
        let (mut position, mut turn, mut new_size) = (pivot, dial.1, size);
        let (mut ground, mut ungroup) = (false, false);
        ui.add_enabled_ui(!locked, |ui| {
            section(ui, "Transform", |ui| {
                row(ui, "Position", |ui| {
                    vec3_edit(ui, &mut position, 0.25, None);
                    ui.response()
                });
                row(ui, "Turn", |ui| {
                    ui.add(egui::DragValue::new(&mut turn).speed(1.0).suffix("°"))
                        .on_hover_text("Turns the model about its middle")
                });
                row(ui, "Size", |ui| {
                    ui.add(
                        egui::DragValue::new(&mut new_size)
                            .speed(0.1)
                            .range(0.01..=10000.0),
                    )
                });
            });
            ui.add_space(theme::SPACE_S);
            ui.horizontal_wrapped(|ui| {
                ground = ui.button("Drop to ground").clicked();
                ungroup = ui
                    .button("Ungroup")
                    .on_hover_text("Edit the parts one by one")
                    .clicked();
            });
        });
        ui.add_space(theme::SPACE_S);
        ui.weak("Pick a material in the Library to cover the whole model.");
        let lab = ui.button("Material Lab…").clicked();
        if lab {
            self.ui_state.material_lab.get_or_insert_default();
        }
        if position != pivot {
            scene.translate(id, position - pivot);
        }
        if turn != dial.1 {
            scene.turn(id, turn - dial.1);
            dial.1 = turn;
        }
        if (new_size - size).abs() > 1e-4 && size > 0.0 {
            scene.resize(id, new_size / size);
        }
        if ground && let Some((lo, _)) = scene.group_bounds(id) {
            scene.translate(id, Vec3::new(0.0, -lo.y, 0.0));
        }
        if ungroup {
            scene.ungroup(id);
        }
    }

    fn sky_editor(&mut self, ui: &mut egui::Ui) {
        let Some(cur) = &mut self.doc.scene.sky else {
            ui.weak("Using a default sky. Extract the CD to browse Bryce's sky presets.");
            return;
        };
        let origin = cur
            .preset
            .as_ref()
            .and_then(|p| self.library.find_preset(p));
        let title = cur
            .preset
            .as_ref()
            .map_or_else(|| cur.name().to_owned(), |p| self.library.sky_label(p));
        ui.horizontal(|ui| {
            ui.strong(title);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if let Some((l, i)) = origin
                    && ui
                        .button("Revert")
                        .on_hover_text("Discard edits to this preset")
                        .clicked()
                {
                    let p = &self.library.skies[l].presets[i];
                    cur.sky = p.sky.clone();
                    if let Some(s) = &p.sun {
                        cur.sun = s.clone();
                    }
                }
            });
        });
        if let Some(t) = origin.and_then(|o| preset_thumb(&self.library.sky_thumbs, o)) {
            let w = ui.available_width().min(260.0);
            ui.add(
                egui::Image::new(t)
                    .fit_to_exact_size(vec2(w, w / theme::SKY_PREVIEW_ASPECT))
                    .corner_radius(theme::RADIUS),
            )
            .on_hover_text("Bryce's own render of this preset, for comparison");
            ui.weak("Bryce's preview of the original preset");
        }
        ui.add_space(theme::SPACE_S);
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
            // The stored direction is in Bryce's frame: z turned round.
            let [x, y, z] = sun.direction;
            let d = [x, y, -z];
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
                sun.direction = [e.cos() * a.sin(), e.sin(), -e.cos() * a.cos()];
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
            let atmosphere = |s: &vybe_formats::sky::Sky| {
                (
                    s.haze_amount,
                    s.haze_color,
                    s.fog_amount,
                    s.fog_height,
                    s.fog_color,
                )
            };
            let before = atmosphere(s);
            slider(ui, "Haze", &mut s.haze_amount, 0.0..=5.0);
            color(ui, "Haze colour", &mut s.haze_color);
            slider(ui, "Fog", &mut s.fog_amount, 0.0..=1.0);
            slider(ui, "Fog height", &mut s.fog_height, 0.0..=5.0);
            color(ui, "Fog colour", &mut s.fog_color);
            // Some skies have haze and fog switched off: editing them turns them on.
            if atmosphere(s) != before {
                s.show_atmosphere();
            }
        });
    }
}

/// The selected object's material: which preset it came from, and the channels the viewport
/// shows; the Material Lab has the rest. Returns true to open the Lab.
fn material_editor(ui: &mut egui::Ui, library: &Library, m: &mut ObjectMaterial) -> bool {
    let origin = m.preset.as_ref().and_then(|p| library.find_material(p));
    ui.add_space(theme::SPACE_S);
    ui.horizontal(|ui| {
        let size = vec2(theme::MATERIAL_SWATCH, theme::MATERIAL_SWATCH);
        match origin.and_then(|o| preset_thumb(&library.material_thumbs, o)) {
            Some(t) => {
                ui.add(
                    egui::Image::new(t)
                        .fit_to_exact_size(size)
                        .corner_radius(theme::RADIUS),
                )
                .on_hover_text("Bryce's own render of this material");
            }
            None => {
                let (r, _) = ui.allocate_exact_size(size, Sense::hover());
                ui.painter()
                    .rect_filled(r, theme::RADIUS, color32(m.base_color()));
            }
        }
        ui.vertical(|ui| {
            match &m.preset {
                // A preset without a real name is called by its library and number already.
                Some(p) if vybe_core::names::meaningful(&p.name).is_none() => {
                    ui.strong(library.material_label(p));
                }
                Some(p) => {
                    ui.strong(library.material_label(p));
                    ui.weak(&p.library);
                }
                None => {
                    ui.strong(m.name());
                    ui.weak("Pick one in Library > Materials");
                }
            }
            if let Some((l, i)) = origin {
                let p = &library.materials[l].presets[i];
                if (m.material != p.material || !m.edited.is_empty())
                    && ui
                        .button("Revert")
                        .on_hover_text("Discard edits to this preset")
                        .clicked()
                {
                    *m = ObjectMaterial::from_preset(&library.materials[l].name, p);
                }
            }
        });
    });
    ui.add_space(theme::SPACE_S);
    let lab = ui
        .button("Material Lab…")
        .on_hover_text("Every channel, with a rendered preview")
        .clicked();
    let mut picked_colour = false;
    let mat = &mut m.material;
    section(ui, "Material", |ui| {
        let diffuse = &mut mat.diffuse_color;
        let textured = diffuse.source.is_textured();
        let changed = row(ui, "Colour", |ui| {
            let r = color_edit(ui, &mut diffuse.color.0);
            if textured {
                r.on_hover_text(
                    "A texture colours this material; picking a colour here replaces it.",
                )
            } else {
                r
            }
        })
        .changed();
        if changed {
            diffuse.source = Source::Own;
            picked_colour = true;
        }
        slider(ui, "Diffusion", &mut mat.diffusion.value, 0.0..=1.0);
        slider(ui, "Ambience", &mut mat.ambience.value, 0.0..=1.0);
        color(ui, "Ambient", &mut mat.ambient_color.color);
        slider(ui, "Specularity", &mut mat.specularity.value, 0.0..=1.0);
        color(ui, "Specular", &mut mat.specular_color.color);
        slider(ui, "Metallicity", &mut mat.metallicity.value, 0.0..=1.0);
        slider(ui, "Reflection", &mut mat.reflection.value, 0.0..=1.0);
        slider(ui, "Transparency", &mut mat.transparency.value, 0.0..=1.0);
        if mat.transparency.value > 0.0 {
            color(ui, "Transparent", &mut mat.transparent_color.color);
            slider(ui, "Refraction", &mut mat.refraction, 0.0..=2.55);
        }
    });
    // A picked colour takes the whole picture off, not just its diffuse part.
    if picked_colour && m.own_picture().is_some() {
        let colour = m.material.diffuse_color.color;
        m.remove_picture();
        m.material.diffuse_color.color = colour;
    }
    lab
}

/// How many times a picture may repeat across an object.
const PICTURE_REPEAT_RANGE: std::ops::RangeInclusive<f64> = 0.1..=100.0;
/// Repeats added per point dragged.
const PICTURE_REPEAT_SPEED: f64 = 0.02;

/// The picture on the selected object. Returns true to ask for an image file.
fn picture_editor(ui: &mut egui::Ui, m: &mut ObjectMaterial, plane: bool) -> bool {
    let (mut pick, mut remove) = (false, false);
    let mut see_through = m.picture_sees_through();
    let shows_another = m.picture_use().is_some();
    section(ui, "Picture", |ui| {
        let Some(p) = m.own_picture_mut() else {
            ui.label("");
            pick = ui
                .button("Add picture…")
                .on_hover_text("Put an image (PNG, JPEG or BMP) on this object")
                .clicked();
            ui.end_row();
            if shows_another {
                ui.label("");
                ui.weak("Shows the material's own picture");
                ui.end_row();
            }
            return;
        };
        row(ui, "Image", |ui| {
            let size = format!("{} × {}", p.image.width, p.image.height);
            ui.label(&p.texture.name).on_hover_text(size)
        });
        // An infinite plane always tiles the picture.
        if !plane {
            row(ui, "Wrap", |ui| {
                ui.horizontal(|ui| {
                    let mode = &mut p.texture.mapping;
                    ui.selectable_value(mode, PICTURE_WRAP, "Around")
                        .on_hover_text("Follow the shape");
                    ui.selectable_value(mode, PICTURE_FLAT, "Flat")
                        .on_hover_text("Project from the front (from above on flat shapes)");
                })
                .response
            });
        }
        for (axis, label) in [(0, "Across"), (1, "Up")] {
            row(ui, label, |ui| {
                let mut n = p.texture.scale[axis] * PICTURE_REPEATS_PER_SCALE;
                let r = ui.add(
                    egui::DragValue::new(&mut n)
                        .speed(PICTURE_REPEAT_SPEED)
                        .range(PICTURE_REPEAT_RANGE)
                        .suffix("×"),
                );
                if r.changed() {
                    p.texture.scale[axis] = n / PICTURE_REPEATS_PER_SCALE;
                }
                r.on_hover_text("How many times the picture repeats")
            });
        }
        if p.image.mask.iter().any(|&a| a < u8::MAX) {
            ui.label("");
            ui.checkbox(&mut see_through, "See-through parts")
                .on_hover_text("Cut the object away where the image is transparent");
            ui.end_row();
        }
        ui.label("");
        ui.horizontal(|ui| {
            pick = ui.button("Replace…").clicked();
            remove = ui.button("Remove").clicked();
        });
        ui.end_row();
    });
    m.set_picture_see_through(see_through);
    if remove {
        m.remove_picture();
    }
    pick
}
