//! The Library panel: shapes, models, terrains and skies to add to the scene.

use eframe::egui::{self, Rect, Sense, Stroke, pos2, vec2};

use super::*;

impl App {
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
                    ui.selectable_value(&mut self.ui_state.tab, t, label);
                }
            });
            ui.add_space(theme::SPACE_S);
            if self.ui_state.tab == Tab::Shapes {
                self.shapes_tab(ui);
                return;
            }
            if !self.library.has_data()
                || (self.ui_state.tab == Tab::Skies && self.library.skies.is_empty())
            {
                ui.add_space(theme::SPACE_L);
                ui.label(
                    "No Bryce library yet. If you own the Bryce 3D CD, import its skies, \
                     models and terrains from the disc or a disc image of it.",
                );
                ui.add_space(theme::SPACE_S);
                if ui
                    .add(egui::Button::new("Import Bryce 3D CD…").fill(theme::ACCENT))
                    .clicked()
                {
                    self.open_disc_import(ui.ctx());
                }
                ui.add_space(theme::SPACE_M);
                ui.weak("You can still drop your own OBJ, DXF or TIFF files onto the window.");
                return;
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.ui_state.search)
                    .hint_text("Search…")
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(theme::SPACE_S);
            let needle = self.ui_state.search.to_lowercase();
            match self.ui_state.tab {
                Tab::Skies => self.skies_tab(ui, &needle),
                Tab::Models => self.assets_tab(ui, &needle, AssetKind::Model),
                Tab::Terrains => self.assets_tab(ui, &needle, AssetKind::Terrain),
                Tab::Shapes => {}
            }
        });
    }

    fn shapes_tab(&mut self, ui: &mut egui::Ui) {
        ui.weak("Click a shape to add it as a new layer.");
        ui.add_space(theme::SPACE_S);
        let mut add = None;
        if self.library.shape_thumbs.is_empty() {
            self.library.shape_thumbs = shape_thumbnails(ui.ctx());
        }
        let (cols, cell) = grid_cells(ui.available_width());
        for (row, chunk) in Primitive::ALL.chunks(cols).enumerate() {
            ui.horizontal(|ui| {
                for (j, &p) in chunk.iter().enumerate() {
                    let pic = self
                        .library
                        .shape_thumbs
                        .get(row * cols + j)
                        .map(TileImage::Ready);
                    let resp = thumb_tile(ui, cell, pic.unwrap_or(TileImage::Loading), p.name());
                    if resp
                        .on_hover_text(format!("Add a {}", p.name().to_lowercase()))
                        .clicked()
                    {
                        add = Some(p);
                    }
                }
            });
            ui.add_space(theme::SPACE_XS);
        }
        if let Some(p) = add {
            self.add_primitive(p);
        }
        ui.add_space(theme::SPACE_L);
        ui.weak("Import your own: drop OBJ, DXF (3DFACE) or greyscale TIFF terrain files onto the window.");
    }

    fn assets_tab(&mut self, ui: &mut egui::Ui, needle: &str, kind: AssetKind) {
        let paths = self
            .library
            .assets
            .iter()
            .filter(|a| a.kind == kind)
            .map(|a| a.path.clone())
            .collect();
        let thumbs = match kind {
            AssetKind::Model => &mut self.library.model_thumbs,
            AssetKind::Terrain => &mut self.library.terrain_thumbs,
        };
        thumbs.start(ui.ctx(), paths);
        let mut add = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                let items: Vec<_> = self
                    .library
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
                    ui.add_space(theme::SPACE_S);
                    ui.strong(&group[0].group);
                    for row in group.chunks(cols) {
                        ui.horizontal(|ui| {
                            for a in row {
                                let thumbs = match kind {
                                    AssetKind::Model => &mut self.library.model_thumbs,
                                    AssetKind::Terrain => &mut self.library.terrain_thumbs,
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
                        ui.add_space(theme::SPACE_XS);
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
        let current = self
            .doc
            .scene
            .sky
            .as_ref()
            .and_then(|c| c.preset.as_ref())
            .and_then(|p| self.library.find_preset(p));
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                for (li, lib) in self.library.skies.iter().enumerate() {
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
                            let img = vec2(cell_w, cell_w / theme::SKY_PREVIEW_ASPECT);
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
                                        match self
                                            .library
                                            .sky_thumbs
                                            .get(li)
                                            .and_then(|l| l.get(pi))
                                        {
                                            Some(Some(t)) => {
                                                painter.image(
                                                    t.id(),
                                                    pic,
                                                    FULL_UV,
                                                    theme::UNTINTED,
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
                                            Stroke::new(2.0, theme::ACCENT)
                                        } else if resp.hovered() {
                                            Stroke::new(1.0, theme::OUTLINE_HOVER)
                                        } else {
                                            Stroke::new(1.0, theme::OUTLINE)
                                        };
                                        painter.rect_stroke(
                                            pic,
                                            2.0,
                                            outline,
                                            egui::StrokeKind::Inside,
                                        );
                                        let galley = painter.layout(
                                            name.to_owned(),
                                            egui::FontId::proportional(theme::FONT_CAPTION),
                                            if selected {
                                                theme::TEXT_STRONG
                                            } else {
                                                theme::TEXT_MUTED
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
                                            theme::UNTINTED,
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
                                ui.add_space(theme::SPACE_XS);
                            }
                        });
                }
            });
        if let Some((l, i)) = clicked {
            self.select_sky(l, i);
            self.doc.scene.selected = None;
            self.ui_state.sky_selected = true;
        }
    }
}
