//! The editor's look, in one place: colours, type sizes, corner radii and the sizes of
//! recurring elements. Panels refer to these by role ("selected row", "muted text"), never by
//! value, so the look can be adjusted, or a light theme added, here alone.

use eframe::egui::{self, Color32, Stroke, Vec2, vec2};

// ------------------------------------------------------------------ surfaces

/// Selection, links, the active tab, drop markers.
pub const ACCENT: Color32 = Color32::from_rgb(56, 132, 230);
/// Side panels.
pub const PANEL: Color32 = Color32::from_rgb(40, 40, 44);
/// Floating windows and dialogs.
pub const WINDOW: Color32 = Color32::from_rgb(44, 44, 48);
/// Text fields and other inset areas.
pub const FIELD: Color32 = Color32::from_rgb(26, 26, 29);
/// Alternating or faintly raised areas.
pub const FAINT: Color32 = Color32::from_rgb(46, 46, 50);
/// Panel title strips and toolbars.
pub const HEADER: Color32 = Color32::from_rgb(30, 30, 33);
/// Behind thumbnails and previews.
pub const WELL: Color32 = Color32::from_rgb(32, 32, 36);
/// Darkens whatever is under it: a layer being dragged, the viewport during a file drop.
pub const SHADE: Color32 = Color32::from_black_alpha(120);
/// The viewport when there's no GPU picture to show.
pub const VIEWPORT_EMPTY: Color32 = Color32::from_gray(30);
/// The corners drawn round each tile being rendered.
pub const TILE_MARKER: Color32 = Color32::from_gray(150);
pub const TILE_MARKER_WIDTH: f32 = 2.0;

// ------------------------------------------------------------------ rows and lines

pub const ROW_SELECTED: Color32 = Color32::from_rgb(52, 74, 104);
pub const ROW_HOVER: Color32 = Color32::from_rgb(52, 52, 57);
/// The line under each layer row.
pub const ROW_DIVIDER: Color32 = Color32::from_rgb(32, 32, 35);
/// The line between the layer toggles and the layer itself.
pub const COLUMN_DIVIDER: Color32 = Color32::from_rgb(60, 60, 66);
/// Around thumbnails and colour swatches.
pub const OUTLINE: Color32 = Color32::from_gray(25);
/// Around a hovered tile.
pub const OUTLINE_HOVER: Color32 = Color32::from_gray(200);

// ------------------------------------------------------------------ widgets

pub const WIDGET: Color32 = Color32::from_rgb(58, 58, 63);
pub const WIDGET_HOVER: Color32 = Color32::from_rgb(72, 72, 78);
pub const WIDGET_ACTIVE: Color32 = Color32::from_rgb(82, 82, 90);
pub const WIDGET_BORDER: Color32 = Color32::from_rgb(28, 28, 31);

pub const ICON: Color32 = Color32::from_gray(200);
pub const ICON_HOVER: Color32 = Color32::WHITE;
/// Icons for things that are off (a hidden layer's eye, an unlocked lock on hover).
pub const ICON_DIM: Color32 = Color32::from_gray(95);

// ------------------------------------------------------------------ text

pub const TEXT: Color32 = Color32::from_gray(215);
/// Selected items and text on dark overlays.
pub const TEXT_STRONG: Color32 = Color32::WHITE;
/// Captions, panel titles, secondary information.
pub const TEXT_MUTED: Color32 = Color32::from_gray(180);
/// Names of hidden layers.
pub const TEXT_FAINT: Color32 = Color32::from_gray(120);
/// Hints drawn over the 3D view.
pub const TEXT_ON_VIEWPORT: Color32 = Color32::from_rgba_premultiplied(170, 170, 170, 170); // white, 2/3 opaque
/// A job that finished well.
pub const SUCCESS: Color32 = Color32::from_rgb(120, 200, 140);

/// The tint that draws an image, or text already given its colour, unchanged.
pub const UNTINTED: Color32 = Color32::WHITE;

/// Stands in for a sky that has no preview picture.
pub const SKY_PLACEHOLDER: Color32 = Color32::from_rgb(90, 140, 210);
/// Stands in for a project that has no thumbnail.
pub const THUMB_PLACEHOLDER: Color32 = Color32::from_gray(60);

// ------------------------------------------------------------------ type

/// Thumbnail captions.
pub const FONT_CAPTION: f32 = 11.0;
/// Panel titles (drawn in capitals).
pub const FONT_TITLE: f32 = 11.5;
/// Hints over the viewport.
pub const FONT_HINT: f32 = 12.0;
/// Layer names.
pub const FONT_ROW: f32 = 13.5;
/// Placeholders in tiles and short notices.
pub const FONT_NOTICE: f32 = 16.0;
/// Big centred messages ("Drop to import") and large placeholders.
pub const FONT_BANNER: f32 = 24.0;

// ------------------------------------------------------------------ shapes and sizes

/// Vertical gaps between groups of controls, smallest to largest.
pub const SPACE_XS: f32 = 2.0;
pub const SPACE_S: f32 = 4.0;
pub const SPACE_M: f32 = 8.0;
pub const SPACE_L: f32 = 12.0;

/// The progress bar in the status strip.
pub const PROGRESS_WIDTH: f32 = 220.0;
pub const PROGRESS_HEIGHT: f32 = 10.0;
/// The dialog shown while an image is exported: its width, the frame (pixels) for the
/// picture so far and its colour before the picture arrives, the margin, button and
/// percentage.
pub const EXPORT_WIDTH: f32 = 700.0;
pub const EXPORT_PREVIEW: [u32; 2] = [448, 252];
pub const EXPORT_MARGIN: i8 = 18;
pub const EXPORT_PREVIEW_EMPTY: Color32 = Color32::from_gray(18);
pub const EXPORT_BUTTON: egui::Vec2 = egui::vec2(96.0, 28.0);
pub const FONT_EXPORT_PERCENT: f32 = 22.0;

/// The Material Lab: its preview (and the pixels rendered for it), its controls' size, its
/// texture pickers, and where it first opens.
pub const MATERIAL_PREVIEW: f32 = 240.0;
pub const MATERIAL_PREVIEW_PIXELS: u32 = 240;
pub const MATERIAL_LAB_WIDTH: f32 = 340.0;
pub const MATERIAL_LAB_HEIGHT: f32 = 600.0;
pub const MATERIAL_SOURCE_WIDTH: f32 = 90.0;
pub const MATERIAL_LAB_AT: [f32; 2] = [8.0, 40.0];

/// The texture editor: its flat view (and the pixels drawn for it), its controls' size, their
/// drop-downs, and where it first opens.
pub const TEXTURE_PREVIEW: f32 = 200.0;
pub const TEXTURE_PREVIEW_PIXELS: usize = 200;
pub const TEXTURE_EDITOR_WIDTH: f32 = 320.0;
pub const TEXTURE_EDITOR_HEIGHT: f32 = 600.0;
pub const TEXTURE_CHOICE_WIDTH: f32 = 150.0;
pub const TEXTURE_EDITOR_AT: [f32; 2] = [660.0, 40.0];

/// Content width of dialogs: most of them, and those with long lists or paths.
pub const DIALOG_WIDTH: f32 = 400.0;
pub const DIALOG_WIDTH_WIDE: f32 = 460.0;
/// The Preferences window's page, and its drop-downs.
pub const PREFERENCES_HEIGHT: f32 = 230.0;
pub const PREFERENCES_CHOICE_WIDTH: f32 = 220.0;
/// A scrolling list inside a dialog stops growing at this height.
pub const DIALOG_LIST_HEIGHT: f32 = 160.0;

/// Default panel sizes (all resizable).
pub const LIBRARY_WIDTH: f32 = 260.0;
pub const INSPECTOR_WIDTH: f32 = 330.0;
pub const LAYERS_HEIGHT: f32 = 300.0;
pub const LAYERS_MIN_HEIGHT: f32 = 140.0;

/// An entry in File → Open Recent: the project's thumbnail, then its name.
pub const RECENT_THUMB: Vec2 = vec2(54.0, 36.0);
pub const RECENT_NAME_WIDTH: f32 = 180.0;

/// Corners of buttons, tiles and swatches.
pub const RADIUS: f32 = 3.0;
/// Corners of small pictures (sky and project thumbnails).
pub const RADIUS_SMALL: f32 = 2.0;
pub const PANEL_TITLE_HEIGHT: f32 = 26.0;
pub const LAYER_ROW_HEIGHT: f32 = 32.0;
pub const SKY_ROW_HEIGHT: f32 = 36.0;
pub const ICON_BUTTON: Vec2 = vec2(26.0, 22.0);
/// Space under a thumbnail tile for its name.
pub const CAPTION_HEIGHT: f32 = 16.0;
/// Preset thumbnails (skies, materials) are at least this wide, this far apart.
pub const PRESET_MIN_WIDTH: f32 = 100.0;
pub const PRESET_GAP: f32 = 6.0;
/// The material preview beside a selected object's material name.
pub const MATERIAL_SWATCH: f32 = 64.0;
/// The aspect ratio of Bryce's sky preview pictures (130 × 86).
pub const SKY_PREVIEW_ASPECT: f32 = 130.0 / 86.0;

/// Applies the theme to egui's own widgets.
pub fn apply(ctx: &egui::Context) {
    ctx.set_visuals(egui::Visuals::dark());
    ctx.global_style_mut(|s| {
        s.spacing.item_spacing = vec2(6.0, 5.0);
        s.spacing.button_padding = vec2(8.0, 3.0);
        let v = &mut s.visuals;
        v.panel_fill = PANEL;
        v.window_fill = WINDOW;
        v.extreme_bg_color = FIELD;
        v.faint_bg_color = FAINT;
        v.selection.bg_fill = ACCENT;
        v.selection.stroke = Stroke::new(1.0, TEXT_STRONG);
        v.hyperlink_color = ACCENT;
        for w in [
            &mut v.widgets.noninteractive,
            &mut v.widgets.inactive,
            &mut v.widgets.hovered,
            &mut v.widgets.active,
            &mut v.widgets.open,
        ] {
            w.corner_radius = egui::CornerRadius::same(RADIUS as u8);
        }
        v.widgets.inactive.weak_bg_fill = WIDGET;
        v.widgets.inactive.bg_fill = WIDGET;
        v.widgets.hovered.weak_bg_fill = WIDGET_HOVER;
        v.widgets.active.weak_bg_fill = WIDGET_ACTIVE;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, WIDGET_BORDER);
    });
}

/// The Terrain Editor: its height map's side, the width of the tools beside it, where it first
/// opens, and the tint over clipped ground.
pub const TERRAIN_CANVAS: f32 = 320.0;
pub const TERRAIN_TOOLS_WIDTH: f32 = 250.0;
pub const TERRAIN_EDITOR_AT: egui::Pos2 = egui::pos2(8.0, 40.0);
pub const TERRAIN_CLIPPED: Color32 = Color32::from_rgb(120, 40, 40);

/// The frame of a side panel: its background, no margin (content adds its own padding).
pub fn panel_frame() -> egui::Frame {
    egui::Frame::NONE
        .fill(PANEL)
        .inner_margin(egui::Margin::ZERO)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Relative luminance-ish brightness, enough to compare greys and near-greys.
    fn lum(c: Color32) -> f32 {
        0.2126 * c.r() as f32 + 0.7152 * c.g() as f32 + 0.0722 * c.b() as f32
    }

    #[test]
    fn text_reads_against_every_surface() {
        for bg in [PANEL, WINDOW, FIELD, HEADER, WELL, ROW_HOVER, ROW_SELECTED] {
            assert!(lum(TEXT) - lum(bg) > 120.0, "TEXT on {bg:?}");
            assert!(lum(TEXT_MUTED) - lum(bg) > 90.0, "TEXT_MUTED on {bg:?}");
            assert!(lum(TEXT_FAINT) - lum(bg) > 30.0, "TEXT_FAINT on {bg:?}");
        }
    }

    #[test]
    fn emphasis_runs_strong_to_faint() {
        assert!(lum(TEXT_STRONG) > lum(TEXT));
        assert!(lum(TEXT) > lum(TEXT_MUTED));
        assert!(lum(TEXT_MUTED) > lum(TEXT_FAINT));
        assert!(lum(ICON_HOVER) > lum(ICON) && lum(ICON) > lum(ICON_DIM));
        assert!(lum(WIDGET_ACTIVE) > lum(WIDGET_HOVER) && lum(WIDGET_HOVER) > lum(WIDGET));
        assert!(
            lum(ROW_HOVER) > lum(PANEL),
            "hover lifts a row off the panel"
        );
    }

    #[test]
    fn panel_frame_uses_the_panel_colour() {
        assert_eq!(panel_frame().fill, PANEL);
    }
}
