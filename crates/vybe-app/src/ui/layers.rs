//! The Layers panel: the scene's objects, newest on top, over the sky.

use eframe::egui::{self, Color32, Rect, Sense, Stroke, pos2, vec2};

use vybe_core::scene::ObjectId;

use super::*;

/// What a click in the Layers panel asks for; applied after the list is drawn.
enum LayerAction {
    Select(ObjectId),
    SelectSky,
    Delete(ObjectId),
    Duplicate(ObjectId),
    /// Move the layer to list index `to` (clamped; 0 is the bottom).
    Move {
        id: ObjectId,
        to: usize,
    },
    Frame(ObjectId),
}

/// Where a dragged layer lands. The panel shows the list newest-first, so display rows run in
/// the opposite order to `Scene::objects`. `from` is the dragged layer's list index and `slot`
/// the gap the pointer is over (0 above the top row … `n` below the bottom one). Returns the
/// list index to move it to, or `None` if it would stay where it is.
fn drop_index(n: usize, from: usize, slot: usize) -> Option<usize> {
    if from >= n || slot > n {
        return None;
    }
    let display_from = n - 1 - from;
    let display_to = if slot > display_from { slot - 1 } else { slot };
    (display_to != display_from).then(|| n - 1 - display_to)
}

impl App {
    pub(crate) fn layers_panel(&mut self, ui: &mut egui::Ui) {
        let mut actions = Vec::new();
        let layers = self.doc.scene.layers();
        // A model is one layer, known by its first part.
        let sel = self
            .doc
            .scene
            .selected
            .and_then(|id| self.doc.scene.members(id).first().copied());
        let sel_index = sel.and_then(|id| layers.iter().position(|&l| l == id));
        header(ui, "Layers", |_| {});

        // Toolbar along the bottom edge, like a layers palette.
        egui::Panel::bottom("layer_tools")
            .frame(
                egui::Frame::NONE
                    .fill(theme::colors(ui.visuals()).header)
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
                        for k in vybe_core::plane::PlaneKind::ALL {
                            if ui.button(k.name()).on_hover_text(k.description()).clicked() {
                                self.add_plane(k);
                            }
                        }
                        ui.separator();
                        if ui.button("Models…").clicked() {
                            self.ui_state.tab = Tab::Models;
                        }
                        if ui.button("Terrains…").clicked() {
                            self.ui_state.tab = Tab::Terrains;
                        }
                    });
                    let has = sel.is_some();
                    if icon_button(ui, Icon::Duplicate, has, "Duplicate layer (Ctrl+D)").clicked()
                        && let Some(i) = sel
                    {
                        actions.push(LayerAction::Duplicate(i));
                    }
                    let n = layers.len();
                    let can_raise = sel_index.is_some_and(|i| i + 1 < n);
                    if icon_button(ui, Icon::Up, can_raise, "Move layer up").clicked()
                        && let (Some(id), Some(i)) = (sel, sel_index)
                    {
                        actions.push(LayerAction::Move { id, to: i + 1 });
                    }
                    let can_lower = sel_index.is_some_and(|i| i > 0);
                    if icon_button(ui, Icon::Down, can_lower, "Move layer down").clicked()
                        && let (Some(id), Some(i)) = (sel, sel_index)
                    {
                        actions.push(LayerAction::Move { id, to: i - 1 });
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        let deletable = self.doc.scene.selected_object().is_some_and(|o| !o.locked);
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
                let n = layers.len();
                // Newest layer on top, as in an image editor's layer stack.
                let mut rows: Vec<(usize, Rect)> = Vec::with_capacity(n);
                for i in (0..n).rev() {
                    let Some(index) = self.doc.scene.index_of(layers[i]) else {
                        continue;
                    };
                    let rect = self.layer_row(ui, index, &mut actions);
                    rows.push((i, rect));
                }
                self.sky_row(ui, &mut actions);
                if n == 0 {
                    ui.add_space(theme::SPACE_M);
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
                    self.doc.scene.selected = None;
                    self.ui_state.sky_selected = true;
                }
                LayerAction::Delete(i) => self.doc.scene.delete(i),
                LayerAction::Duplicate(i) => {
                    self.doc.scene.duplicate(i);
                }
                LayerAction::Move { id, to } => {
                    let layers = self.doc.scene.layers();
                    if let Some(from) = layers.iter().position(|&l| l == id) {
                        self.doc.scene.move_layer(from, to);
                    }
                }
                LayerAction::Frame(i) => {
                    self.select_object(Some(i));
                    self.frame_selected();
                }
            }
        }
    }

    /// One layer row (the object, or model, at list index `index`): visibility, lock, swatch, name, and a
    /// delete button on hover.
    fn layer_row(
        &mut self,
        ui: &mut egui::Ui,
        index: usize,
        actions: &mut Vec<LayerAction>,
    ) -> Rect {
        let i = self.doc.scene.objects[index].id;
        let members = self.doc.scene.members(i);
        let selected = self
            .doc
            .scene
            .selected
            .is_some_and(|s| members.contains(&s));
        let dragging = self.ui_state.layer_drag == Some(i);
        let (rect, resp) = ui.allocate_exact_size(
            vec2(ui.available_width(), theme::LAYER_ROW_HEIGHT),
            Sense::click_and_drag(),
        );
        let id = ui.make_persistent_id(("layer", i.0));
        let o = &mut self.doc.scene.objects[index];
        let hovered = resp.hovered() || resp.contains_pointer();

        let p = ui.painter();
        let bg = if selected {
            theme::colors(ui.visuals()).row_selected
        } else if hovered {
            theme::colors(ui.visuals()).row_hover
        } else {
            Color32::TRANSPARENT
        };
        p.rect_filled(rect, 0.0, bg);
        p.line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            Stroke::new(1.0, theme::colors(ui.visuals()).row_divider),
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
            Stroke::new(1.0, theme::colors(ui.visuals()).column_divider),
        );
        // The material: Bryce's sphere for a preset, its colour otherwise.
        let thumb = o
            .material
            .preset
            .as_ref()
            .and_then(|m| self.library.find_material(m))
            .and_then(|at| preset_thumb(&self.library.material_thumbs, at));
        match thumb {
            Some(t) => {
                p.image(t.id(), swatch, FULL_UV, theme::UNTINTED);
            }
            None => {
                p.rect_filled(swatch, theme::RADIUS, color32(o.material.base_color()));
            }
        }
        p.rect_stroke(
            swatch,
            3.0,
            Stroke::new(1.0, theme::colors(ui.visuals()).outline),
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
            theme::colors(ui.visuals()).icon_hover
        } else {
            theme::colors(ui.visuals()).icon
        };
        paint_icon(
            ui.painter(),
            eye,
            Icon::Eye(o.visible),
            if o.visible {
                eye_col
            } else {
                theme::colors(ui.visuals()).icon_dim
            },
        );
        let show = eye_resp.clicked().then_some(!o.visible);

        let lock_resp = ui
            .interact(lock, id.with("lock"), Sense::click())
            .on_hover_text(if o.locked {
                "Unlock layer"
            } else {
                "Lock layer: can't be picked, moved or deleted"
            });
        if o.locked || lock_resp.hovered() {
            let c = if o.locked {
                theme::colors(ui.visuals()).icon
            } else {
                theme::colors(ui.visuals()).icon_dim
            };
            paint_icon(ui.painter(), lock, Icon::Lock(o.locked), c);
        }
        let lock_now = lock_resp.clicked().then_some(!o.locked);

        let mut title = o
            .group
            .as_ref()
            .map_or_else(|| o.name.clone(), |g| g.name.clone());
        let mut renamed = false;
        if self.ui_state.renaming == Some(i) {
            let edit = ui.put(
                name.shrink2(vec2(0.0, 5.0)),
                egui::TextEdit::singleline(&mut title).id(id.with("rename")),
            );
            renamed = edit.changed() || edit.lost_focus();
            if !edit.has_focus() && !edit.lost_focus() {
                edit.request_focus();
            }
            if edit.lost_focus() {
                self.ui_state.renaming = None;
                if title.trim().is_empty() {
                    title = "Layer".into();
                }
            }
        } else {
            let color = if !o.visible {
                theme::colors(ui.visuals()).text_faint
            } else if selected {
                theme::colors(ui.visuals()).text_strong
            } else {
                theme::colors(ui.visuals()).text
            };
            let galley = ui.painter().layout_no_wrap(
                title.clone(),
                egui::FontId::proportional(theme::FONT_ROW),
                color,
            );
            let pos = pos2(name.left(), name.center().y - galley.size().y / 2.0);
            ui.painter().with_clip_rect(name).galley(pos, galley, color);
        }

        let locked = o.locked;
        // The row's switches and name count for every part.
        for &m in &members {
            let Some(o) = self.doc.scene.get_mut(m) else {
                continue;
            };
            if let Some(v) = show {
                o.visible = v;
            }
            if let Some(v) = lock_now {
                o.locked = v;
            }
            if renamed {
                match &mut o.group {
                    Some(g) => g.name = title.clone(),
                    None => o.name = title.clone(),
                }
            }
        }

        if (hovered || selected) && !locked {
            let t = ui
                .interact(trash, id.with("trash"), Sense::click())
                .on_hover_text("Delete layer");
            paint_icon(
                ui.painter(),
                trash,
                Icon::Trash,
                if t.hovered() {
                    theme::colors(ui.visuals()).icon_hover
                } else {
                    theme::colors(ui.visuals()).icon
                },
            );
            if t.clicked() {
                actions.push(LayerAction::Delete(i));
            }
        }

        if dragging {
            ui.painter().rect_filled(rect, 0.0, theme::SHADE);
        }
        if resp.clicked() {
            actions.push(LayerAction::Select(i));
        }
        if resp.double_clicked() {
            self.ui_state.renaming = Some(i);
        }
        if resp.drag_started() {
            self.ui_state.layer_drag = Some(i);
            actions.push(LayerAction::Select(i));
        }
        resp.on_hover_text("Click to select · double-click to rename · drag to reorder")
            .context_menu(|ui| {
                if ui.button("Rename").clicked() {
                    self.ui_state.renaming = Some(i);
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
                        id: i,
                        to: usize::MAX,
                    });
                    ui.close();
                }
                if ui.button("Send to bottom").clicked() {
                    actions.push(LayerAction::Move { id: i, to: 0 });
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
        let (rect, resp) = ui.allocate_exact_size(
            vec2(ui.available_width(), theme::SKY_ROW_HEIGHT),
            Sense::click(),
        );
        let p = ui.painter();
        let bg = if self.ui_state.sky_selected {
            theme::colors(ui.visuals()).row_selected
        } else if resp.hovered() {
            theme::colors(ui.visuals()).row_hover
        } else {
            Color32::TRANSPARENT
        };
        p.rect_filled(rect, 0.0, bg);
        let thumb = Rect::from_min_size(rect.min + vec2(50.0, 5.0), vec2(39.0, 26.0));
        let (name, tex) = match &self.doc.scene.sky {
            Some(c) => (
                format!(
                    "Sky · {}",
                    c.preset
                        .as_ref()
                        .map_or_else(|| c.name().to_owned(), |p| self.library.sky_label(p))
                ),
                c.preset
                    .as_ref()
                    .and_then(|p| self.library.find_preset(p))
                    .and_then(|o| preset_thumb(&self.library.sky_thumbs, o)),
            ),
            None => ("Sky · default".to_owned(), None),
        };
        match tex {
            Some(t) => {
                p.image(t.id(), thumb, FULL_UV, theme::UNTINTED);
            }
            None => {
                p.rect_filled(thumb, theme::RADIUS_SMALL, theme::SKY_PLACEHOLDER);
            }
        }
        p.rect_stroke(
            thumb,
            2.0,
            Stroke::new(1.0, theme::colors(ui.visuals()).outline),
            egui::StrokeKind::Inside,
        );
        let lock = Rect::from_min_size(
            pos2(rect.left() + 28.0, rect.top()),
            vec2(22.0, rect.height()),
        );
        paint_icon(
            p,
            lock,
            Icon::Lock(true),
            theme::colors(ui.visuals()).icon_dim,
        );
        p.text(
            pos2(thumb.right() + 8.0, rect.center().y),
            egui::Align2::LEFT_CENTER,
            name,
            egui::FontId::proportional(theme::FONT_ROW),
            if self.ui_state.sky_selected {
                theme::colors(ui.visuals()).text_strong
            } else {
                theme::colors(ui.visuals()).text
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
        let Some(id) = self.ui_state.layer_drag else {
            return;
        };
        let layers = self.doc.scene.layers();
        let Some(from) = layers
            .iter()
            .position(|&l| l == id)
            .filter(|_| !rows.is_empty())
        else {
            self.ui_state.layer_drag = None;
            return;
        };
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
            Stroke::new(2.5, theme::ACCENT),
        );
        ui.painter()
            .circle_filled(pos2(l + 5.0, y), 3.5, theme::ACCENT);
        ui.ctx().set_cursor_icon(egui::CursorIcon::Grabbing);

        if ui.input(|i| !i.pointer.primary_down()) {
            self.ui_state.layer_drag = None;
            if let Some(to) = drop_index(rows.len(), from, slot) {
                actions.push(LayerAction::Move { id, to });
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drop_index_maps_display_slots_to_list_positions() {
        // List [A, B, C] shows as C, B, A. Slots: 0 above C, 1 between C and B, … 3 below A.
        let (a, b, c) = (0, 1, 2);
        assert_eq!(drop_index(3, a, 0), Some(2), "A dropped on top");
        assert_eq!(drop_index(3, c, 3), Some(0), "C dropped at the bottom");
        assert_eq!(drop_index(3, a, 2), None, "just above itself: no move");
        assert_eq!(drop_index(3, a, 3), None, "just below itself: no move");
        assert_eq!(drop_index(3, b, 0), Some(2));
        assert_eq!(drop_index(3, b, 3), Some(0));
        assert_eq!(drop_index(3, 5, 0), None, "unknown layer");
        assert_eq!(drop_index(3, a, 9), None, "slot out of range");
        assert_eq!(drop_index(0, 0, 0), None);
    }
}
