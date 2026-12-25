//! Light or dark: the user's choice, and what the desktop wants when the choice is to
//! follow it.
//!
//! On macOS and Windows the windowing library reports the desktop's theme. On Linux it
//! doesn't, so the desktop portal is asked (through `gdbus`), at start and whenever the
//! window regains focus, which it does after the theme is changed in the system's menus.

use eframe::egui::{Theme, ThemePreference};

use crate::settings::ThemeChoice;

/// What the desktop wants, where this has to be asked for. `None` if it doesn't say, or
/// where the windowing library already knows.
pub fn desktop_theme() -> Option<Theme> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let out = std::process::Command::new("gdbus")
        .args(["call", "--session", "--timeout", "1"])
        .args(["--dest", "org.freedesktop.portal.Desktop"])
        .args(["--object-path", "/org/freedesktop/portal/desktop"])
        .args(["--method", "org.freedesktop.portal.Settings.Read"])
        .args(["org.freedesktop.appearance", "color-scheme"])
        .output()
        .ok()?;
    parse_color_scheme(std::str::from_utf8(&out.stdout).ok()?)
}

/// The portal's answer, as `gdbus` prints it: 1 asks for dark, 2 for light, 0 for neither.
fn parse_color_scheme(reply: &str) -> Option<Theme> {
    let value = reply.split_once("uint32 ")?.1;
    match value.chars().next()? {
        '1' => Some(Theme::Dark),
        '2' => Some(Theme::Light),
        _ => None,
    }
}

/// What egui is told. `desktop` is [`desktop_theme`]'s answer; `told_by_window` says the
/// windowing library knows the desktop's theme itself. Dark when nobody can say.
pub fn preference(
    choice: ThemeChoice,
    desktop: Option<Theme>,
    told_by_window: bool,
) -> ThemePreference {
    match choice {
        ThemeChoice::Dark => ThemePreference::Dark,
        ThemeChoice::Light => ThemePreference::Light,
        ThemeChoice::System if told_by_window => ThemePreference::System,
        ThemeChoice::System => match desktop {
            Some(Theme::Light) => ThemePreference::Light,
            _ => ThemePreference::Dark,
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_portals_answer_is_understood() {
        assert_eq!(parse_color_scheme("(<<uint32 1>>,)\n"), Some(Theme::Dark));
        assert_eq!(parse_color_scheme("(<<uint32 2>>,)\n"), Some(Theme::Light));
        for nothing in ["(<<uint32 0>>,)", "", "Error: no such interface", "uint32 "] {
            assert_eq!(parse_color_scheme(nothing), None, "{nothing:?}");
        }
    }

    #[test]
    fn a_chosen_theme_wins_over_the_desktops() {
        let light = Some(Theme::Light);
        for told in [false, true] {
            assert_eq!(
                preference(ThemeChoice::Dark, light, told),
                ThemePreference::Dark
            );
            assert_eq!(
                preference(ThemeChoice::Light, None, told),
                ThemePreference::Light
            );
        }
    }

    #[test]
    fn following_the_system_takes_whichever_source_knows() {
        let system = |desktop, told| preference(ThemeChoice::System, desktop, told);
        assert_eq!(system(Some(Theme::Light), false), ThemePreference::Light);
        assert_eq!(system(Some(Theme::Dark), false), ThemePreference::Dark);
        assert_eq!(system(None, false), ThemePreference::Dark);
        assert_eq!(system(None, true), ThemePreference::System);
    }
}
