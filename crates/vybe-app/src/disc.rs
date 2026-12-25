//! File → Import Bryce 3D CD…: builds the user's private Bryce library from their own disc,
//! a mounted copy of it, or a disc image, without the command line (same as `vybe3d import`).

use std::path::PathBuf;

use eframe::egui;
use vybe_import::{Options, Progress, Source};

use crate::app::App;
use crate::document::Command;
use crate::task::{Status, Task};
use crate::ui::theme;

enum Msg {
    Progress(f32, &'static str),
    Done(Result<(PathBuf, vybe_import::Summary), String>),
}

struct Job {
    from: String,
    task: Task<Msg>,
    fraction: f32,
    stage: &'static str,
}

/// The Import Bryce 3D CD window.
#[derive(Default)]
pub struct DiscImport {
    pub open: bool,
    /// Discs found in the drives; `None` while looking.
    discs: Option<Vec<Source>>,
    scan: Option<Task<Vec<Source>>>,
    job: Option<Job>,
    /// The last import's outcome, shown until the window closes.
    outcome: Option<Result<String, String>>,
}

impl DiscImport {
    pub fn busy(&self) -> bool {
        self.job.is_some()
    }

    /// The window should look for discs: it has no list yet and isn't already looking or
    /// importing.
    fn needs_scan(&self) -> bool {
        !self.busy() && self.discs.is_none() && self.scan.is_none()
    }
}

/// Overall progress (0–1) and what's happening: copying is ~90% of the work, unpacking the rest.
fn progress_step(p: &Progress) -> (f32, &'static str) {
    const COPYING_SHARE: f32 = 0.9;
    let part = |done: f32, total: f32| done / total.max(1.0);
    match *p {
        Progress::Copying { done, total, .. } => (
            COPYING_SHARE * part(done as f32, total as f32),
            "Copying disc files",
        ),
        Progress::Unpacking { done, total } => (
            COPYING_SHARE + (1.0 - COPYING_SHARE) * part(done as f32, total as f32),
            "Unpacking program files",
        ),
    }
}

impl App {
    pub(crate) fn open_disc_import(&mut self, ctx: &egui::Context) {
        self.disc.open = true;
        self.disc.outcome = None;
        if !self.disc.busy() {
            self.scan_for_discs(ctx);
        }
    }

    fn scan_for_discs(&mut self, ctx: &egui::Context) {
        if self.disc.scan.is_some() {
            return;
        }
        // Probing drives can spin up a disc: keep it off the UI thread.
        self.disc.discs = None;
        self.disc.scan = Some(Task::run(ctx, vybe_import::find_discs));
    }

    /// Copies the Bryce 3D CD at `source` into the standard library folder, in the background.
    pub(crate) fn start_disc_import(&mut self, ctx: &egui::Context, source: Source) {
        if self.disc.busy() {
            return;
        }
        self.disc.open = true;
        self.disc.outcome = None;
        let Some(dest) = vybe_import::default_library_dir() else {
            self.disc.outcome = Some(Err(
                "Couldn't work out where to keep the library on this computer.".into(),
            ));
            return;
        };
        let from = source.path().display().to_string();
        let task = Task::spawn(ctx, move |sink| {
            let mut last = -1i32;
            let mut progress = |p: Progress| {
                let (f, stage) = progress_step(&p);
                let pct = (f * 100.0) as i32;
                if pct != last {
                    last = pct;
                    sink.send(Msg::Progress(f, stage));
                }
            };
            let result = vybe_import::import(&source, &dest, Options::USER, &mut progress)
                .map(|s| (dest, s))
                .map_err(|e| e.to_string());
            sink.send(Msg::Done(result));
        });
        self.disc.job = Some(Job {
            from,
            task,
            fraction: 0.0,
            stage: "Checking the disc",
        });
    }

    fn poll_disc_import(&mut self, ctx: &egui::Context) {
        if let Some(scan) = &mut self.disc.scan {
            match scan.poll() {
                Status::Running => {}
                Status::Sent(found) => {
                    self.disc.discs = Some(found);
                    self.disc.scan = None;
                }
                Status::Ended => {
                    self.disc.discs = Some(Vec::new());
                    self.disc.scan = None;
                }
            }
        }
        let Some(job) = &mut self.disc.job else {
            return;
        };
        let mut done = None;
        loop {
            match job.task.poll() {
                Status::Sent(Msg::Progress(f, stage)) => {
                    job.fraction = f;
                    job.stage = stage;
                }
                Status::Sent(Msg::Done(r)) => {
                    done = Some(r);
                    break;
                }
                Status::Running => break,
                Status::Ended => {
                    done = Some(Err("The import stopped unexpectedly.".into()));
                    break;
                }
            }
        }
        let Some(result) = done else {
            return;
        };
        self.disc.job = None;
        self.disc.open = true;
        self.disc.outcome = Some(match result {
            Ok((dest, s)) => {
                self.use_library(ctx, dest);
                Ok(format!(
                    "Done: {} disc files and {} program files imported. {}",
                    s.cd_files, s.prog_files, self.ui_state.status
                ))
            }
            Err(e) => Err(e),
        });
    }

    /// Polls background work and draws the Import Bryce 3D CD window.
    pub(crate) fn disc_import_frame(&mut self, ctx: &egui::Context) {
        self.poll_disc_import(ctx);
        if !self.disc.open {
            return;
        }
        let busy = self.disc.busy();
        if self.disc.needs_scan() {
            self.scan_for_discs(ctx);
        }
        let mut close = false;
        let mut pick = None;
        let mut import = None;
        let mut rescan = false;
        let modal = egui::Modal::new(egui::Id::unique("bryce-cd")).show(ctx, |ui| {
            ui.set_width(theme::DIALOG_WIDTH_WIDE);
            ui.heading("Import Bryce 3D CD");
            ui.add_space(theme::SPACE_M);
            ui.label(
                "vybe3d can use the skies, models and terrains from your own Bryce 3D CD. \
                 They're copied into a private library on this computer: vybe3d doesn't \
                 include or download them.",
            );
            ui.add_space(theme::SPACE_S);
            ui.label(
                egui::RichText::new(
                    "Only import from a disc you own, or an image you made of it yourself. \
                     Please don't share your library.",
                )
                .strong(),
            );
            ui.add_space(theme::SPACE_M);
            match self.library.cache.data_dir() {
                Some(d) => ui.weak(format!("Library in use: {}", d.display())),
                None => ui.weak("No library set up yet."),
            };
            ui.separator();

            if let Some(job) = &self.disc.job {
                ui.add_space(theme::SPACE_M);
                ui.label(format!("Importing from {}", job.from));
                ui.add(
                    egui::ProgressBar::new(job.fraction)
                        .show_percentage()
                        .animate(true),
                );
                ui.weak(format!("{}…", job.stage));
                ui.add_space(theme::SPACE_M);
                return;
            }

            match &self.disc.outcome {
                Some(Ok(msg)) => {
                    ui.colored_label(theme::colors(ui.visuals()).success, msg);
                    ui.separator();
                }
                Some(Err(e)) => {
                    ui.colored_label(ui.visuals().error_fg_color, e);
                    ui.separator();
                }
                None => {}
            }

            ui.strong("From a disc in the drive");
            match &self.disc.discs {
                None => {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.weak("Looking for a Bryce 3D disc…");
                    });
                }
                Some(discs) if discs.is_empty() => {
                    ui.horizontal(|ui| {
                        ui.weak("No Bryce 3D disc found.");
                        if ui.small_button("Look again").clicked() {
                            rescan = true;
                        }
                    });
                }
                Some(discs) => {
                    for d in discs {
                        ui.horizontal(|ui| {
                            ui.label(d.path().display().to_string());
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add(egui::Button::new("Import").fill(theme::ACCENT))
                                        .clicked()
                                    {
                                        import = Some(d.clone());
                                    }
                                },
                            );
                        });
                    }
                }
            }
            ui.add_space(theme::SPACE_M);
            ui.strong("From a disc image or a copy of the disc");
            ui.horizontal(|ui| {
                if ui.button("Choose Disc Image…").clicked() {
                    pick = Some(Command::PickDiscImage);
                }
                if ui.button("Choose Folder…").clicked() {
                    pick = Some(Command::PickDiscFolder);
                }
            });
            ui.weak("Disc images: .iso, or a macOS \"DVD/CD master\" (.cdr) from Disk Utility.");
            ui.add_space(theme::SPACE_L);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.button("Close").clicked() {
                    close = true;
                }
            });
        });
        if rescan {
            self.scan_for_discs(ctx);
        }
        if let Some(source) = import {
            self.start_disc_import(ctx, source);
        }
        if let Some(c) = pick {
            self.command(c);
        }
        if !busy && (close || modal.should_close()) {
            self.disc.open = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn progress_runs_from_zero_to_one() {
        let steps = [
            progress_step(&Progress::Copying {
                done: 0,
                total: 0,
                path: "",
            }),
            progress_step(&Progress::Copying {
                done: 50,
                total: 100,
                path: "/a",
            }),
            progress_step(&Progress::Unpacking { done: 0, total: 93 }),
            progress_step(&Progress::Unpacking {
                done: 93,
                total: 93,
            }),
        ];
        let f: Vec<f32> = steps.iter().map(|s| s.0).collect();
        assert_eq!(f[0], 0.0, "an empty disc doesn't divide by zero");
        assert!(
            f.windows(2).all(|w| w[0] <= w[1]),
            "never goes backwards: {f:?}"
        );
        assert!((f[3] - 1.0).abs() < 1e-6);
        assert_eq!(steps[1].1, "Copying disc files");
        assert_eq!(steps[3].1, "Unpacking program files");
    }

    /// Regression: starting an import before any scan left "Looking for a disc…" spinning
    /// forever once the import finished.
    #[test]
    fn scans_when_there_is_no_disc_list() {
        let ctx = egui::Context::default();
        let mut d = DiscImport::default();
        assert!(d.needs_scan());
        d.scan = Some(Task::run(&ctx, Vec::new));
        assert!(!d.needs_scan(), "one scan at a time");
        d.scan = None;
        d.discs = Some(Vec::new());
        assert!(!d.needs_scan(), "already have a list");
        d.discs = None;
        d.job = Some(Job {
            from: String::new(),
            task: Task::run(&ctx, || Msg::Progress(0.0, "")),
            fraction: 0.0,
            stage: "",
        });
        assert!(!d.needs_scan(), "not while importing");
        d.job = None;
        assert!(
            d.needs_scan(),
            "after an import ends without a list, look again"
        );
    }
}
