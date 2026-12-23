//! File → Import Bryce 3D CD…: builds the user's private Bryce library from their own disc,
//! a mounted copy of it, or a disc image, without the command line (same as `vybe3d import`).

use std::path::PathBuf;
use std::sync::mpsc::{Receiver, TryRecvError, channel};

use eframe::egui;
use vybe_import::{Options, Progress, Source};

use crate::App;
use crate::document::Command;

enum Msg {
    Progress(f32, &'static str),
    Done(Result<(PathBuf, vybe_import::Summary), String>),
}

struct Job {
    from: String,
    rx: Receiver<Msg>,
    fraction: f32,
    stage: &'static str,
}

/// The Import Bryce 3D CD window.
#[derive(Default)]
pub struct DiscImport {
    pub open: bool,
    /// Discs found in the drives; `None` while looking.
    discs: Option<Vec<Source>>,
    scan: Option<Receiver<Vec<Source>>>,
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
    match *p {
        Progress::Copying { done, total, .. } => (
            0.9 * done as f32 / total.max(1) as f32,
            "Copying disc files",
        ),
        Progress::Unpacking { done, total } => (
            0.9 + 0.1 * done as f32 / total.max(1) as f32,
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
        let (tx, rx) = channel();
        let repaint = ctx.clone();
        // Probing drives can spin up a disc: keep it off the UI thread.
        std::thread::spawn(move || {
            let _ = tx.send(vybe_import::find_discs());
            repaint.request_repaint();
        });
        self.disc.discs = None;
        self.disc.scan = Some(rx);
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
        let (tx, rx) = channel();
        let repaint = ctx.clone();
        let from = source.path().display().to_string();
        std::thread::spawn(move || {
            let mut last = -1i32;
            let mut progress = |p: Progress| {
                let (f, stage) = progress_step(&p);
                let pct = (f * 100.0) as i32;
                if pct != last {
                    last = pct;
                    let _ = tx.send(Msg::Progress(f, stage));
                    repaint.request_repaint();
                }
            };
            let result = vybe_import::import(&source, &dest, Options::USER, &mut progress)
                .map(|s| (dest, s))
                .map_err(|e| e.to_string());
            let _ = tx.send(Msg::Done(result));
            repaint.request_repaint();
        });
        self.disc.job = Some(Job {
            from,
            rx,
            fraction: 0.0,
            stage: "Checking the disc",
        });
    }

    fn poll_disc_import(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.disc.scan
            && let Ok(found) = rx.try_recv()
        {
            self.disc.discs = Some(found);
            self.disc.scan = None;
        }
        let Some(job) = &mut self.disc.job else {
            return;
        };
        let mut done = None;
        loop {
            match job.rx.try_recv() {
                Ok(Msg::Progress(f, stage)) => {
                    job.fraction = f;
                    job.stage = stage;
                }
                Ok(Msg::Done(r)) => {
                    done = Some(r);
                    break;
                }
                Err(TryRecvError::Empty) => break,
                Err(TryRecvError::Disconnected) => {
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
                    s.cd_files, s.prog_files, self.status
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
            ui.set_width(460.0);
            ui.heading("Import Bryce 3D CD");
            ui.add_space(6.0);
            ui.label(
                "vybe3d can use the skies, models and terrains from your own Bryce 3D CD. \
                 They're copied into a private library on this computer: vybe3d doesn't \
                 include or download them.",
            );
            ui.add_space(4.0);
            ui.label(
                egui::RichText::new(
                    "Only import from a disc you own, or an image you made of it yourself. \
                     Please don't share your library.",
                )
                .strong(),
            );
            ui.add_space(8.0);
            match &self.data_dir {
                Some(d) => ui.weak(format!("Library in use: {}", d.display())),
                None => ui.weak("No library set up yet."),
            };
            ui.separator();

            if let Some(job) = &self.disc.job {
                ui.add_space(6.0);
                ui.label(format!("Importing from {}", job.from));
                ui.add(
                    egui::ProgressBar::new(job.fraction)
                        .show_percentage()
                        .animate(true),
                );
                ui.weak(format!("{}…", job.stage));
                ui.add_space(6.0);
                return;
            }

            match &self.disc.outcome {
                Some(Ok(msg)) => {
                    ui.colored_label(egui::Color32::from_rgb(120, 200, 140), msg);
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
                                        .add(egui::Button::new("Import").fill(crate::ui::ACCENT))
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
            ui.add_space(8.0);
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
            ui.add_space(10.0);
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
        let mut d = DiscImport::default();
        assert!(d.needs_scan());
        let (_tx, rx) = channel();
        d.scan = Some(rx);
        assert!(!d.needs_scan(), "one scan at a time");
        d.scan = None;
        d.discs = Some(Vec::new());
        assert!(!d.needs_scan(), "already have a list");
        d.discs = None;
        let (_tx, rx) = channel();
        d.job = Some(Job {
            from: String::new(),
            rx,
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
