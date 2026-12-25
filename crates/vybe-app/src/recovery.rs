//! Autosave and crash recovery: while there are unsaved changes, a copy of the document is
//! written to the configuration folder now and then. A clean save or quit removes it; one
//! left behind is offered at the next start.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use eframe::egui;
use vybe_core::project;
use vybe_core::scene::Scene;

use crate::app::App;
use crate::ui::theme;

/// The autosave of the vybe3d with process id `pid`.
pub fn file_for(dir: &Path, pid: u32) -> PathBuf {
    dir.join(format!("recovery-{pid}.{}", project::EXTENSION))
}

/// The process id an autosave's name carries.
fn owner(path: &Path) -> Option<u32> {
    let name = path.file_name()?.to_str()?;
    let stem = name.strip_suffix(&format!(".{}", project::EXTENSION))?;
    stem.strip_prefix("recovery-")?.parse().ok()
}

/// Whether that process is still running. Only Linux can say; elsewhere it's taken to have
/// stopped, so its work is offered rather than lost.
pub fn is_running(pid: u32) -> bool {
    cfg!(target_os = "linux") && Path::new(&format!("/proc/{pid}")).exists()
}

/// Autosaves left in `dir` by a vybe3d that is no longer running, newest first.
pub fn left_behind(dir: &Path, running: impl Fn(u32) -> bool) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<_> = entries
        .filter_map(|e| {
            let e = e.ok()?;
            let pid = owner(&e.path())?;
            (!running(pid)).then(|| (e.metadata().and_then(|m| m.modified()).ok(), e.path()))
        })
        .collect();
    found.sort_by(|a, b| b.cmp(a));
    found.into_iter().map(|(_, p)| p).collect()
}

/// What [`Autosave::due`] asks for.
#[derive(Debug, PartialEq)]
pub enum Due {
    /// Write the document to this file.
    Write(PathBuf),
    Nothing,
}

/// This run's autosave, and those found from earlier runs.
pub struct Autosave {
    dir: Option<PathBuf>,
    /// When the clock last started.
    since: Instant,
    /// What the recovery file holds, if there is one.
    written: Option<Scene>,
    found: Vec<PathBuf>,
}

impl Autosave {
    pub fn new(dir: Option<PathBuf>) -> Self {
        let found = dir
            .as_deref()
            .map(|d| left_behind(d, is_running))
            .unwrap_or_default();
        Self {
            dir,
            since: Instant::now(),
            written: None,
            found,
        }
    }

    fn own(&self) -> Option<PathBuf> {
        Some(file_for(self.dir.as_deref()?, std::process::id()))
    }

    /// Leaves earlier runs' files for another start.
    pub fn ask_later(&mut self) {
        self.found.clear();
    }

    /// The question about earlier work is on screen.
    pub fn asking(&self) -> bool {
        !self.found.is_empty()
    }

    /// Call each frame. A saved document needs no recovery file; an unsaved one is written
    /// every `minutes` (0: never) when it has changed.
    pub fn due(&mut self, now: Instant, minutes: u32, dirty: bool, scene: &Scene) -> Due {
        if !dirty {
            self.remove();
            self.since = now;
            return Due::Nothing;
        }
        let interval = Duration::from_secs(u64::from(minutes) * 60);
        if minutes == 0
            || now.saturating_duration_since(self.since) < interval
            || self.written.as_ref().is_some_and(|w| w.same_content(scene))
        {
            return Due::Nothing;
        }
        self.since = now;
        self.own().map_or(Due::Nothing, Due::Write)
    }

    pub fn wrote(&mut self, scene: &Scene) {
        self.written = Some(scene.clone());
    }

    /// Deletes this run's recovery file.
    pub fn remove(&mut self) {
        if self.written.take().is_some()
            && let Some(path) = self.own()
        {
            let _ = std::fs::remove_file(path);
        }
    }

    /// Takes over the newest earlier file as this run's own, so it's kept until saved.
    fn adopt(&mut self) -> Option<PathBuf> {
        let from = (!self.found.is_empty()).then(|| self.found.remove(0))?;
        let own = self.own()?;
        std::fs::rename(from, &own).ok()?;
        self.found.clear();
        Some(own)
    }

    fn discard(&mut self) {
        for path in self.found.drain(..) {
            let _ = std::fs::remove_file(path);
        }
    }
}

impl App {
    /// Autosaves when it's time, and asks about work left by a run that didn't end cleanly.
    pub(crate) fn recovery_frame(&mut self, ctx: &egui::Context) {
        if self.autosave.asking() {
            self.recovery_dialog(ctx);
            return;
        }
        if self.auto_export.is_some() {
            return;
        }
        let dirty = self.is_dirty();
        let minutes = self.settings.autosave_minutes;
        // Not mid-drag: the scene is only half changed.
        if !ctx.input(|i| i.pointer.any_down())
            && let Due::Write(path) =
                self.autosave
                    .due(Instant::now(), minutes, dirty, &self.doc.scene)
        {
            let doc = project::Project {
                scene: &self.doc.scene,
                camera: Some(self.doc.camera.to_doc()),
                thumbnail: None,
            };
            let made = path.parent().map_or(Ok(()), std::fs::create_dir_all);
            match made
                .map_err(|e| e.to_string())
                .and_then(|()| project::save(&path, &doc).map_err(|e| e.to_string()))
            {
                Ok(()) => self.autosave.wrote(&self.doc.scene),
                Err(e) => self.ui_state.status = format!("Couldn't autosave: {e}"),
            }
        }
        if dirty && minutes > 0 {
            // Wake up for it even if nothing else is happening.
            ctx.request_repaint_after(Duration::from_secs(60));
        }
    }

    fn recovery_dialog(&mut self, ctx: &egui::Context) {
        let (mut recover, mut discard, mut later) = (false, false, false);
        egui::Modal::new(egui::Id::unique("recover")).show(ctx, |ui| {
            ui.set_width(theme::DIALOG_WIDTH);
            ui.heading("Recover unsaved work?");
            ui.add_space(theme::SPACE_M);
            ui.label("vybe3d didn't close properly last time, and kept a copy of your changes.");
            ui.add_space(theme::SPACE_L);
            ui.horizontal(|ui| {
                discard = ui.button("Discard").clicked();
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    recover = ui.button("Recover").clicked();
                    later = ui.button("Ask me later").clicked();
                });
            });
        });
        if recover {
            self.recover();
        } else if discard {
            self.autosave.discard();
        } else if later {
            self.autosave.ask_later();
        }
    }

    /// Opens the recovery copy as an unsaved, untitled document.
    fn recover(&mut self) {
        let Some(path) = self.autosave.adopt() else {
            self.file.error = Some("The recovery copy couldn't be opened.".into());
            self.autosave.ask_later();
            return;
        };
        self.open(&path);
        if self.file.path.as_ref() != Some(&path) {
            return; // It couldn't be read; `open` said why.
        }
        self.file.path = None;
        self.file
            .recent
            .retain(|p| p.file_name() != path.file_name());
        // Unsaved: it differs from an empty document.
        self.file.saved = Scene::default();
        self.autosave.wrote(&self.doc.scene);
        self.ui_state.status = "Recovered your unsaved work. Save it to keep it.".into();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use vybe_core::mesh::Primitive;
    use vybe_core::scene::Object;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vybe-auto-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn it_writes_on_time_and_only_changes() {
        let dir = temp("due");
        let mut a = Autosave::new(Some(dir.clone()));
        let start = a.since;
        let later = |s| start + Duration::from_secs(s);
        let mut scene = Scene::default();
        scene.add(Object::new("a", Primitive::Cube.mesh(), 1.0));
        let own = file_for(&dir, std::process::id());
        assert_eq!(a.due(later(59), 1, true, &scene), Due::Nothing);
        assert_eq!(a.due(later(600), 0, true, &scene), Due::Nothing);
        assert_eq!(a.due(later(60), 1, true, &scene), Due::Write(own.clone()));
        std::fs::write(&own, b"x").unwrap();
        a.wrote(&scene);
        assert_eq!(a.due(later(200), 1, true, &scene), Due::Nothing);
        scene.objects[0].position.x = 3.0;
        assert_eq!(a.due(later(200), 1, true, &scene), Due::Write(own.clone()));
        // Saved: the copy goes.
        assert_eq!(a.due(later(201), 1, false, &scene), Due::Nothing);
        assert!(!own.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn earlier_work_is_adopted_or_discarded() {
        let dir = temp("adopt");
        // A process id no system hands out.
        let old = file_for(&dir, u32::MAX);
        std::fs::write(&old, b"x").unwrap();
        let mut a = Autosave::new(Some(dir.clone()));
        assert!(a.asking());
        let own = a.adopt().unwrap();
        assert!(!a.asking() && own.exists() && !old.exists());
        std::fs::write(&old, b"x").unwrap();
        let mut a = Autosave::new(Some(dir.clone()));
        a.discard();
        assert!(!a.asking() && !old.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_autosaves_of_stopped_programs_are_offered() {
        let dir = std::env::temp_dir().join(format!("vybe-recovery-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        for name in [
            "recovery-11.vybe",
            "recovery-22.vybe",
            "recovery-x.vybe",
            "settings.json",
        ] {
            std::fs::write(dir.join(name), b"x").unwrap();
        }
        assert_eq!(left_behind(&dir, |pid| pid == 22), [file_for(&dir, 11)]);
        assert!(left_behind(&dir.join("none"), |_| false).is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn this_program_counts_as_running() {
        if cfg!(target_os = "linux") {
            assert!(is_running(std::process::id()));
        }
    }
}
