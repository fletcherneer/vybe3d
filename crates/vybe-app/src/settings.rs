//! The user's preferences (Edit › Preferences…), kept in `settings.json` in their
//! configuration folder, with the file that unsaved work is autosaved to beside it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Shadow map sizes to choose from, smallest first.
pub const SHADOW_SIZES: [u32; 3] = [1024, 2048, 4096];
/// How much faster or slower than usual the camera can be set to move.
pub const SPEED_RANGE: std::ops::RangeInclusive<f32> = 0.25..=4.0;
/// Interface size, as a multiple of the usual.
pub const UI_SCALE_RANGE: std::ops::RangeInclusive<f32> = 0.75..=2.0;
/// Undo steps kept.
pub const UNDO_RANGE: std::ops::RangeInclusive<usize> = 10..=1000;
/// Minutes between autosaves; 0 turns them off.
pub const AUTOSAVE_RANGE: std::ops::RangeInclusive<u32> = 0..=60;

/// Which colours the interface takes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeChoice {
    /// Whatever the desktop uses.
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// The graphics card that draws the viewport ([`crate::gpu::Adapter::id`]); the system's
    /// choice when `None`. Takes effect on restart.
    pub viewport_gpu: Option<String>,
    /// Processor threads for rendering; 0 uses them all.
    pub render_threads: usize,
    /// Smooth the viewport's edges (4× multisampling).
    pub antialiasing: bool,
    pub shadow_size: u32,
    pub orbit_speed: f32,
    pub pan_speed: f32,
    pub zoom_speed: f32,
    pub invert_orbit: bool,
    pub invert_zoom: bool,
    pub autosave_minutes: u32,
    /// Where Export Image starts, and the size preset it has selected.
    pub export_dir: Option<PathBuf>,
    pub export_preset: usize,
    /// Where the imported Bryce library is, when it isn't in the usual place.
    pub library_dir: Option<PathBuf>,
    pub theme: ThemeChoice,
    pub ui_scale: f32,
    pub undo_steps: usize,
    // The View menu.
    pub show_grid: bool,
    pub shadows: bool,
    pub animate_clouds: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            viewport_gpu: None,
            render_threads: 0,
            antialiasing: true,
            shadow_size: 2048,
            orbit_speed: 1.0,
            pan_speed: 1.0,
            zoom_speed: 1.0,
            invert_orbit: false,
            invert_zoom: false,
            autosave_minutes: 5,
            export_dir: None,
            export_preset: 2,
            library_dir: None,
            theme: ThemeChoice::System,
            ui_scale: 1.0,
            undo_steps: 200,
            show_grid: true,
            shadows: true,
            animate_clouds: false,
        }
    }
}

impl Settings {
    /// Every value within its limits, whatever the file held.
    pub fn sanitized(mut self) -> Self {
        let within = |v: f32, r: std::ops::RangeInclusive<f32>| {
            if v.is_finite() {
                v.clamp(*r.start(), *r.end())
            } else {
                1.0
            }
        };
        self.orbit_speed = within(self.orbit_speed, SPEED_RANGE);
        self.pan_speed = within(self.pan_speed, SPEED_RANGE);
        self.zoom_speed = within(self.zoom_speed, SPEED_RANGE);
        self.ui_scale = within(self.ui_scale, UI_SCALE_RANGE);
        if !SHADOW_SIZES.contains(&self.shadow_size) {
            self.shadow_size = Self::default().shadow_size;
        }
        self.export_preset = self.export_preset.min(crate::export::PRESETS.len() - 1);
        self.autosave_minutes = self.autosave_minutes.min(*AUTOSAVE_RANGE.end());
        self.undo_steps = self
            .undo_steps
            .clamp(*UNDO_RANGE.start(), *UNDO_RANGE.end());
        self
    }

    /// Orbit movements are multiplied by this.
    pub fn orbit_factor(&self) -> f32 {
        if self.invert_orbit {
            -self.orbit_speed
        } else {
            self.orbit_speed
        }
    }

    /// The camera distance's factor for a zoom gesture that usually multiplies it by `by`.
    pub fn zoom_by(&self, by: f32) -> f32 {
        let power = if self.invert_zoom { -1.0 } else { 1.0 };
        by.max(f32::MIN_POSITIVE).powf(power * self.zoom_speed)
    }

    /// The settings in `path`: the defaults if there are none yet or they can't be read.
    pub fn load(path: &Path) -> Self {
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<Self>(&b).ok())
            .unwrap_or_default()
            .sanitized()
    }

    /// Writes them beside `path` first, so a crash can't leave half a file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("partial");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self)?)?;
        std::fs::rename(tmp, path)
    }
}

/// vybe3d's folder for settings and autosaves.
pub fn config_dir() -> Option<PathBuf> {
    let var = |name| std::env::var_os(name).map(PathBuf::from);
    let base = if cfg!(windows) {
        var("APPDATA")
    } else if cfg!(target_os = "macos") {
        var("HOME").map(|h| h.join("Library/Application Support"))
    } else {
        var("XDG_CONFIG_HOME")
            .filter(|p| p.is_absolute())
            .or_else(|| var("HOME").map(|h| h.join(".config")))
    }?;
    Some(base.join("vybe3d"))
}

pub fn settings_path() -> Option<PathBuf> {
    Some(config_dir()?.join("settings.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_theme_follows_the_system_unless_chosen() {
        let read = |json: &str| serde_json::from_str::<Settings>(json).unwrap().theme;
        assert_eq!(Settings::default().theme, ThemeChoice::System);
        // Settings saved before there was a choice.
        assert_eq!(read("{}"), ThemeChoice::System);
        assert_eq!(read(r#"{"theme": "light"}"#), ThemeChoice::Light);
        assert_eq!(read(r#"{"theme": "dark"}"#), ThemeChoice::Dark);
    }

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("vybe-settings-{name}-{}", std::process::id()))
    }

    #[test]
    fn they_are_saved_and_read_back() {
        let dir = temp("save");
        let path = dir.join("deeper").join("settings.json");
        let s = Settings {
            viewport_gpu: Some("Some card".into()),
            orbit_speed: 2.0,
            show_grid: false,
            ..Default::default()
        };
        s.save(&path).unwrap();
        assert_eq!(Settings::load(&path), s);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn speeds_and_directions_shape_the_camera_controls() {
        let mut s = Settings::default();
        assert_eq!((s.orbit_factor(), s.zoom_by(0.5)), (1.0, 0.5));
        s.invert_orbit = true;
        s.invert_zoom = true;
        s.orbit_speed = 2.0;
        assert_eq!((s.orbit_factor(), s.zoom_by(0.5)), (-2.0, 2.0));
    }

    #[test]
    fn missing_damaged_or_wild_files_give_usable_settings() {
        let path = temp("bad");
        assert_eq!(Settings::load(&path), Settings::default());
        std::fs::write(&path, b"{ not json").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        // Unknown and missing fields are fine; values out of range are pulled in.
        std::fs::write(
            &path,
            br#"{"orbit_speed": 99, "shadow_size": 7, "undo_steps": 0, "render_gpu": "removed"}"#,
        )
        .unwrap();
        let s = Settings::load(&path);
        assert_eq!(
            (s.orbit_speed, s.shadow_size, s.undo_steps, s.pan_speed),
            (4.0, 2048, 10, 1.0)
        );
        std::fs::remove_file(path).unwrap();
    }
}
