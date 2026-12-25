//! The menu bar and toolbar.

use eframe::egui;

use super::*;

impl App {
    pub(crate) fn menu_bar(&mut self, ui: &mut egui::Ui) {
        egui::MenuBar::new().ui(ui, |ui| {
            ui.label(egui::RichText::new("vybe3d").strong().color(theme::ACCENT));
            ui.add_space(theme::SPACE_M);
            ui.menu_button("File", |ui| self.file_menu(ui));
            ui.menu_button("Edit", |ui| {
                if ui
                    .add_enabled(
                        self.doc.history.can_undo(),
                        egui::Button::new("Undo").shortcut_text("Ctrl+Z"),
                    )
                    .clicked()
                {
                    self.doc.history.undo(&mut self.doc.scene);
                }
                if ui
                    .add_enabled(
                        self.doc.history.can_redo(),
                        egui::Button::new("Redo").shortcut_text("Ctrl+Shift+Z"),
                    )
                    .clicked()
                {
                    self.doc.history.redo(&mut self.doc.scene);
                }
                ui.separator();
                let has = self.doc.scene.selected.is_some();
                if ui
                    .add_enabled(
                        has,
                        egui::Button::new("Duplicate layer").shortcut_text("Ctrl+D"),
                    )
                    .clicked()
                {
                    self.doc.scene.duplicate_selected();
                }
                if ui
                    .add_enabled(has, egui::Button::new("Delete layer").shortcut_text("Del"))
                    .clicked()
                {
                    self.doc.scene.delete_selected();
                }
                if ui
                    .add(egui::Button::new("Deselect").shortcut_text("Esc"))
                    .clicked()
                {
                    self.doc.scene.selected = None;
                    self.ui_state.sky_selected = false;
                }
                ui.separator();
                if ui
                    .add(egui::Button::new("Preferences…").shortcut_text("Ctrl+,"))
                    .clicked()
                {
                    self.open_preferences(ui.ctx());
                }
            });
            ui.menu_button("View", |ui| {
                ui.checkbox(&mut self.settings.show_grid, "Ground grid");
                ui.checkbox(&mut self.settings.shadows, "Shadows");
                ui.checkbox(&mut self.settings.animate_clouds, "Animate clouds");
                ui.separator();
                if ui
                    .add(egui::Button::new("Frame selection").shortcut_text("F"))
                    .clicked()
                {
                    self.frame_selected();
                }
                if ui.button("Frame all").clicked() {
                    self.doc.scene.selected = None;
                    self.frame_selected();
                }
                if ui.button("Face the sun").clicked() {
                    self.face_sun();
                }
                if ui.button("Reset camera").clicked() {
                    self.doc.camera = Camera::default();
                }
                ui.separator();
                ui.add(
                    egui::Slider::new(
                        &mut self.doc.camera.fov_deg,
                        vybe_core::camera::Camera::MIN_FOV..=vybe_core::camera::Camera::MAX_FOV,
                    )
                    .text("Field of view"),
                );
            });
            ui.menu_button("Render", |ui| {
                if ui
                    .add(egui::Button::new("Render").shortcut_text("Ctrl+R"))
                    .clicked()
                {
                    self.start_render(ui.ctx());
                }
                if ui
                    .add_enabled(
                        self.ui_state.render.is_some(),
                        egui::Button::new("Back to the live view").shortcut_text("Esc"),
                    )
                    .clicked()
                {
                    self.close_render();
                }
            });
            ui.separator();
            if icon_button(ui, Icon::Frame, true, "Frame all").clicked() {
                self.doc.scene.selected = None;
                self.frame_selected();
            }
            if icon_button(ui, Icon::Undo, self.doc.history.can_undo(), "Undo (Ctrl+Z)").clicked() {
                self.doc.history.undo(&mut self.doc.scene);
            }
            if icon_button(
                ui,
                Icon::Redo,
                self.doc.history.can_redo(),
                "Redo (Ctrl+Shift+Z)",
            )
            .clicked()
            {
                self.doc.history.redo(&mut self.doc.scene);
            }
        });
    }
}
