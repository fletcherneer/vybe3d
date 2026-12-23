//! The Properties panel: the selected object's placement and colour, or the sky's settings.

use eframe::egui::{self, Sense, vec2};

use super::*;

impl App {
    pub(crate) fn properties_panel(&mut self, ui: &mut egui::Ui) {
        header(ui, "Properties", |_| {});
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                padded(ui, |ui| {
                    if self.doc.scene.selected_object().is_some() {
                        self.object_editor(ui);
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
        let Some(o) = self.doc.scene.selected_object_mut() else {
            return;
        };
        ui.horizontal(|ui| {
            let (r, _) = ui.allocate_exact_size(vec2(18.0, 18.0), Sense::hover());
            ui.painter().rect_filled(r, theme::RADIUS, color32(o.color));
            ui.add(egui::TextEdit::singleline(&mut o.name).desired_width(f32::INFINITY));
        });
        ui.horizontal(|ui| {
            ui.checkbox(&mut o.visible, "Visible");
            ui.checkbox(&mut o.locked, "Locked");
            ui.weak(format!("{} triangles", o.mesh.triangle_count()));
        });
        ui.add_space(theme::SPACE_S);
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
        ui.horizontal(|ui| {
            ui.strong(cur.name().trim());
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
        if let Some(t) = origin.and_then(|o| sky_thumb(&self.library.sky_thumbs, o)) {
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
