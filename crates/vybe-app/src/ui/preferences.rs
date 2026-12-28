//! Edit › Preferences…: the user's [`Settings`], by tab. Changes apply as they're made.

use std::path::{Path, PathBuf};

use eframe::egui;

use crate::app::App;
use crate::export::PRESETS;
use crate::gpu::{self, Adapter};
use crate::settings::{self, Settings};
use crate::task::{Status, Task};
use crate::ui::theme;
use crate::ui::theme_picker::theme_picker;

#[derive(Debug, Clone, Copy, Default, PartialEq)]
enum Tab {
    #[default]
    Performance,
    Controls,
    Files,
    Interface,
}

const TABS: [(Tab, &str); 4] = [
    (Tab::Performance, "Performance"),
    (Tab::Controls, "Camera and controls"),
    (Tab::Files, "Files"),
    (Tab::Interface, "Interface"),
];

/// Which folder a folder dialog is for.
#[derive(Clone, Copy, PartialEq)]
enum Folder {
    Export,
    Library,
}

/// The Preferences window, while it's open.
pub struct Preferences {
    tab: Tab,
    /// The graphics cards, being looked for.
    looking: Option<Task<Vec<Adapter>>>,
    cards: Vec<Adapter>,
    picking: Option<(Folder, Task<Option<PathBuf>>)>,
    /// Why the last folder chosen wasn't taken.
    problem: Option<String>,
}

impl Preferences {
    pub fn open(ctx: &egui::Context) -> Self {
        Self {
            tab: Tab::default(),
            looking: Some(Task::run(ctx, gpu::detect)),
            cards: Vec::new(),
            picking: None,
            problem: None,
        }
    }

    fn poll(&mut self, settings: &mut Settings) {
        if let Some(task) = &mut self.looking {
            match task.poll() {
                Status::Sent(cards) => (self.cards, self.looking) = (cards, None),
                Status::Ended => self.looking = None,
                Status::Running => {}
            }
        }
        if let Some((what, task)) = &mut self.picking {
            let what = *what;
            match task.poll() {
                Status::Sent(Some(dir)) => {
                    self.picking = None;
                    self.problem = take_folder(settings, what, dir).err();
                }
                Status::Sent(None) | Status::Ended => self.picking = None,
                Status::Running => {}
            }
        }
    }

    fn pick(&mut self, ctx: &egui::Context, frame: &eframe::Frame, what: Folder) {
        let dialog = rfd::AsyncFileDialog::new()
            .set_parent(frame)
            .set_title("Choose a folder")
            .pick_folder();
        let task = Task::run(ctx, move || {
            pollster::block_on(dialog).map(|h| h.path().to_path_buf())
        });
        self.picking = Some((what, task));
    }
}

/// Sets the folder chosen for `what`, if it will do.
fn take_folder(settings: &mut Settings, what: Folder, dir: PathBuf) -> Result<(), String> {
    match what {
        Folder::Export => settings.export_dir = Some(dir),
        Folder::Library => {
            // An imported library, or a folder of the CD's contents as developers keep it.
            if !vybe_import::is_library(&dir) && !dir.join("cd").is_dir() {
                return Err(format!("{} holds no imported library", dir.display()));
            }
            settings.library_dir = Some(dir);
        }
    }
    Ok(())
}

impl App {
    pub(crate) fn preferences_window(&mut self, ctx: &egui::Context, frame: &eframe::Frame) {
        let Some(p) = &mut self.ui_state.preferences else {
            return;
        };
        let s = &mut self.settings;
        p.poll(s);
        let mut pick = None;
        let mut close = false;
        let mut reset = false;
        let framed =
            egui::Frame::popup(&ctx.global_style()).inner_margin(theme::PREFERENCES_MARGIN);
        let modal = egui::Modal::new(egui::Id::unique("preferences")).frame(framed);
        let modal = modal.show(ctx, |ui| {
            ui.set_width(theme::DIALOG_WIDTH_WIDE);
            ui.heading("Preferences");
            ui.add_space(theme::SPACE_M);
            ui.horizontal(|ui| {
                for (tab, name) in TABS {
                    ui.selectable_value(&mut p.tab, tab, name);
                }
            });
            ui.separator();
            // The same height on every tab, so the buttons stay put.
            ui.allocate_ui(
                egui::vec2(theme::DIALOG_WIDTH_WIDE, theme::PREFERENCES_HEIGHT),
                |ui| {
                    ui.set_min_height(theme::PREFERENCES_HEIGHT);
                    if p.tab == Tab::Interface {
                        theme_picker(ui, &mut s.theme);
                        ui.add_space(theme::SPACE_L);
                    }
                    egui::Grid::new("preferences-grid")
                        .num_columns(2)
                        .spacing([theme::SPACE_L, theme::SPACE_M])
                        .show(ui, |ui| match p.tab {
                            Tab::Performance => performance(ui, s, &p.cards, p.looking.is_some()),
                            Tab::Controls => controls(ui, s),
                            Tab::Files => pick = files(ui, s),
                            Tab::Interface => interface(ui, s),
                        });
                    if let Some(problem) = p.problem.as_ref().filter(|_| p.tab == Tab::Files) {
                        ui.colored_label(ui.visuals().warn_fg_color, problem);
                    }
                },
            );
            ui.separator();
            ui.horizontal(|ui| {
                reset = ui.button("Restore defaults").clicked();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    close = ui.button("Done").clicked();
                });
            });
        });
        if reset {
            *s = Settings::default();
        }
        if let Some(what) = pick
            && p.picking.is_none()
        {
            p.problem = None;
            p.pick(ctx, frame, what);
        }
        if close || modal.should_close() {
            self.ui_state.preferences = None;
        }
    }
}

fn row(ui: &mut egui::Ui, label: &str, add: impl FnOnce(&mut egui::Ui)) {
    ui.label(label);
    add(ui);
    ui.end_row();
}

/// A drop-down of `choices`; `shown` names the current value even if it isn't one of them.
fn combo<T: PartialEq + Clone>(
    ui: &mut egui::Ui,
    id: &str,
    value: &mut T,
    shown: String,
    choices: impl IntoIterator<Item = (T, String)>,
) {
    egui::ComboBox::from_id_salt(id)
        .width(theme::PREFERENCES_CHOICE_WIDTH)
        .selected_text(shown)
        .show_ui(ui, |ui| {
            for (v, name) in choices {
                ui.selectable_value(value, v, name);
            }
        });
}

fn card_name(id: &Option<String>, cards: &[Adapter], none: &str) -> String {
    match id {
        None => none.to_owned(),
        Some(id) => cards
            .iter()
            .find(|c| c.id() == *id)
            .map_or_else(|| format!("{id} (not found)"), Adapter::label),
    }
}

fn performance(ui: &mut egui::Ui, s: &mut Settings, cards: &[Adapter], looking: bool) {
    row(ui, "Viewport graphics card", |ui| {
        if looking {
            ui.spinner();
            return;
        }
        let shown = card_name(&s.viewport_gpu, cards, "Automatic");
        let choices = std::iter::once((None, "Automatic".to_owned()))
            .chain(cards.iter().map(|c| (Some(c.id()), c.label())));
        combo(ui, "viewport-gpu", &mut s.viewport_gpu, shown, choices);
    });
    row(ui, "", |ui| {
        ui.weak("A new card is used from the next start.");
    });
    row(ui, "Rendering threads", |ui| {
        let all = std::thread::available_parallelism().map_or(1, usize::from);
        let name = |n: usize| match n {
            0 => format!("All ({all})"),
            n => n.to_string(),
        };
        let choices = (0..all).map(|n| (n, name(n)));
        let shown = name(s.render_threads);
        combo(ui, "threads", &mut s.render_threads, shown, choices);
    });
    row(ui, "Viewport anti-aliasing", |ui| {
        ui.checkbox(&mut s.antialiasing, "Smooth edges");
    });
    row(ui, "Viewport shadow quality", |ui| {
        let names = ["Low", "Medium", "High"];
        let name = |size| {
            settings::SHADOW_SIZES
                .iter()
                .position(|&x| x == size)
                .map_or("Medium", |i| names[i])
                .to_owned()
        };
        let choices = settings::SHADOW_SIZES.map(|v| (v, name(v)));
        let shown = name(s.shadow_size);
        combo(ui, "shadows", &mut s.shadow_size, shown, choices);
    });
}

fn controls(ui: &mut egui::Ui, s: &mut Settings) {
    for (label, speed) in [
        ("Orbit speed", &mut s.orbit_speed),
        ("Pan speed", &mut s.pan_speed),
        ("Zoom speed", &mut s.zoom_speed),
    ] {
        row(ui, label, |ui| {
            ui.add(
                egui::Slider::new(speed, settings::SPEED_RANGE)
                    .logarithmic(true)
                    .max_decimals(2)
                    .suffix("×"),
            );
        });
    }
    row(ui, "Direction", |ui| {
        ui.vertical(|ui| {
            ui.checkbox(&mut s.invert_orbit, "Invert orbit");
            ui.checkbox(&mut s.invert_zoom, "Invert zoom");
        });
    });
}

/// A folder setting: what it is, and buttons to change it. True when a new one is wanted.
fn folder(ui: &mut egui::Ui, dir: &mut Option<PathBuf>, none: &str) -> bool {
    let mut choose = false;
    ui.vertical(|ui| {
        ui.label(
            dir.as_deref()
                .map_or_else(|| none.to_owned(), |d: &Path| d.display().to_string()),
        );
        ui.horizontal(|ui| {
            choose = ui.button("Choose…").clicked();
            if ui
                .add_enabled(dir.is_some(), egui::Button::new("Use the usual"))
                .clicked()
            {
                *dir = None;
            }
        });
    });
    choose
}

fn files(ui: &mut egui::Ui, s: &mut Settings) -> Option<Folder> {
    let mut pick = None;
    row(ui, "Autosave for recovery", |ui| {
        let name = |m: u32| match m {
            0 => "Off".to_owned(),
            1 => "Every minute".to_owned(),
            m => format!("Every {m} minutes"),
        };
        let choices = [0, 1, 2, 5, 10, 15, 30].map(|m| (m, name(m)));
        let shown = name(s.autosave_minutes);
        combo(ui, "autosave", &mut s.autosave_minutes, shown, choices);
    });
    row(ui, "Export folder", |ui| {
        if folder(ui, &mut s.export_dir, "Beside the project") {
            pick = Some(Folder::Export);
        }
    });
    row(ui, "Export size", |ui| {
        let name = |i: usize| PRESETS.get(i).map_or("Custom", |p| p.0).to_owned();
        let shown = name(s.export_preset);
        let choices = (0..PRESETS.len()).map(|i| (i, name(i)));
        combo(ui, "export-size", &mut s.export_preset, shown, choices);
    });
    row(ui, "Bryce library", |ui| {
        if folder(ui, &mut s.library_dir, "The usual place") {
            pick = Some(Folder::Library);
        }
    });
    pick
}

fn interface(ui: &mut egui::Ui, s: &mut Settings) {
    row(ui, "Interface size", |ui| {
        let name = |v: f32| format!("{:.0}%", v * 100.0);
        let choices = [0.75, 0.9, 1.0, 1.1, 1.25, 1.5, 1.75, 2.0].map(|v| (v, name(v)));
        let shown = name(s.ui_scale);
        combo(ui, "ui-size", &mut s.ui_scale, shown, choices);
    });
    row(ui, "Undo steps kept", |ui| {
        ui.add(egui::Slider::new(&mut s.undo_steps, settings::UNDO_RANGE).logarithmic(true));
    });
    row(ui, "View", |ui| {
        ui.vertical(|ui| {
            ui.checkbox(&mut s.show_grid, "Ground grid");
            ui.checkbox(&mut s.shadows, "Shadows");
            ui.checkbox(&mut s.animate_clouds, "Animate clouds");
        });
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_folder_with_a_library_is_taken_for_one() {
        let dir = std::env::temp_dir().join(format!("vybe-prefs-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let mut s = Settings::default();
        assert!(take_folder(&mut s, Folder::Library, dir.clone()).is_err());
        assert_eq!(s.library_dir, None);
        std::fs::create_dir_all(dir.join("cd")).unwrap();
        take_folder(&mut s, Folder::Library, dir.clone()).unwrap();
        assert_eq!(s.library_dir, Some(dir.clone()));
        take_folder(&mut s, Folder::Export, dir.join("anywhere")).unwrap();
        assert_eq!(s.export_dir, Some(dir.join("anywhere")));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn clicking_a_theme_card_chooses_it() {
        let ctx = egui::Context::default();
        theme::apply(&ctx);
        let mut choice = settings::ThemeChoice::System;
        let mut frame = |events| {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(460.0, 300.0),
                )),
                events,
                ..Default::default()
            };
            let mut out = ctx.run_ui(input, |ui| theme_picker(ui, &mut choice));
            out.textures_delta.clear();
            choice
        };
        let click = |x: f32| {
            let pos = egui::pos2(x, 50.0);
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            vec![egui::Event::PointerMoved(pos), button(true), button(false)]
        };
        frame(Vec::new());
        assert_eq!(frame(click(230.0)), settings::ThemeChoice::Dark);
        assert_eq!(frame(click(390.0)), settings::ThemeChoice::Light);
        assert_eq!(frame(click(70.0)), settings::ThemeChoice::System);
    }

    #[test]
    fn a_missing_card_is_said_to_be_missing() {
        assert_eq!(card_name(&None, &[], "Automatic"), "Automatic");
        assert_eq!(card_name(&Some("Old".into()), &[], "x"), "Old (not found)");
    }
}
