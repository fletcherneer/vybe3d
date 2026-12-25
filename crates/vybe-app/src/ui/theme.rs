//! The editor's look, in one place: colours, type sizes, corner radii and the sizes of
//! recurring elements. Panels refer to these by role ("selected row", "muted text"), never by
//! value, so the look can be adjusted here alone. What differs between light and dark is in
//! [`Palette`].

use eframe::egui::{self, Color32, Stroke, Vec2, vec2};

/// The colours that differ between the light and dark themes, by role.
pub struct Palette {
    /// Side panels.
    pub panel: Color32,
    /// Floating windows and dialogs.
    pub window: Color32,
    /// Text fields and other inset areas.
    pub field: Color32,
    /// Alternating or faintly raised areas.
    pub faint: Color32,
    /// Panel title strips and toolbars.
    pub header: Color32,
    /// Behind thumbnails and previews.
    pub well: Color32,
    /// The viewport when there's no GPU picture to show.
    pub viewport_empty: Color32,
    pub row_selected: Color32,
    pub row_hover: Color32,
    /// The line under each layer row.
    pub row_divider: Color32,
    /// The line between the layer toggles and the layer itself.
    pub column_divider: Color32,
    /// Around thumbnails and colour swatches.
    pub outline: Color32,
    /// Around a hovered tile.
    pub outline_hover: Color32,
    pub widget: Color32,
    pub widget_hover: Color32,
    pub widget_active: Color32,
    pub widget_border: Color32,
    pub icon: Color32,
    pub icon_hover: Color32,
    /// Icons for things that are off (a hidden layer's eye, an unlocked lock on hover).
    pub icon_dim: Color32,
    pub text: Color32,
    /// Selected items and text on dark overlays.
    pub text_strong: Color32,
    /// Captions, panel titles, secondary information.
    pub text_muted: Color32,
    /// Names of hidden layers.
    pub text_faint: Color32,
    /// A job that finished well.
    pub success: Color32,
    /// Stands in for a project that has no thumbnail.
    pub thumb_placeholder: Color32,
    /// Multiplies the Library's own drawings of shapes, which are pale.
    pub shape_tint: Color32,
}

pub const DARK: Palette = Palette {
    panel: Color32::from_rgb(40, 40, 44),
    window: Color32::from_rgb(44, 44, 48),
    field: Color32::from_rgb(26, 26, 29),
    faint: Color32::from_rgb(46, 46, 50),
    header: Color32::from_rgb(30, 30, 33),
    well: Color32::from_rgb(32, 32, 36),
    viewport_empty: Color32::from_gray(30),
    row_selected: Color32::from_rgb(52, 74, 104),
    row_hover: Color32::from_rgb(52, 52, 57),
    row_divider: Color32::from_rgb(32, 32, 35),
    column_divider: Color32::from_rgb(60, 60, 66),
    outline: Color32::from_gray(25),
    outline_hover: Color32::from_gray(200),
    widget: Color32::from_rgb(58, 58, 63),
    widget_hover: Color32::from_rgb(72, 72, 78),
    widget_active: Color32::from_rgb(82, 82, 90),
    widget_border: Color32::from_rgb(28, 28, 31),
    icon: Color32::from_gray(200),
    icon_hover: Color32::WHITE,
    icon_dim: Color32::from_gray(95),
    text: Color32::from_gray(215),
    text_strong: Color32::WHITE,
    text_muted: Color32::from_gray(180),
    text_faint: Color32::from_gray(120),
    success: Color32::from_rgb(120, 200, 140),
    thumb_placeholder: Color32::from_gray(60),
    shape_tint: Color32::WHITE,
};

pub const LIGHT: Palette = Palette {
    panel: Color32::from_rgb(236, 236, 239),
    window: Color32::from_rgb(246, 246, 248),
    field: Color32::from_rgb(255, 255, 255),
    faint: Color32::from_rgb(230, 230, 234),
    header: Color32::from_rgb(224, 224, 228),
    well: Color32::from_rgb(198, 198, 205),
    viewport_empty: Color32::from_gray(200),
    row_selected: Color32::from_rgb(188, 213, 246),
    row_hover: Color32::from_rgb(220, 220, 226),
    row_divider: Color32::from_rgb(214, 214, 219),
    column_divider: Color32::from_rgb(200, 200, 207),
    outline: Color32::from_gray(170),
    outline_hover: Color32::from_gray(70),
    widget: Color32::from_rgb(218, 218, 224),
    widget_hover: Color32::from_rgb(204, 204, 212),
    widget_active: Color32::from_rgb(188, 188, 198),
    widget_border: Color32::from_rgb(198, 198, 205),
    icon: Color32::from_gray(65),
    icon_hover: Color32::BLACK,
    icon_dim: Color32::from_gray(160),
    text: Color32::from_gray(40),
    text_strong: Color32::BLACK,
    text_muted: Color32::from_gray(80),
    text_faint: Color32::from_gray(140),
    success: Color32::from_rgb(30, 125, 60),
    thumb_placeholder: Color32::from_gray(190),
    shape_tint: Color32::from_gray(175),
};

/// The palette that goes with `visuals`.
pub fn colors(visuals: &egui::Visuals) -> &'static Palette {
    if visuals.dark_mode { &DARK } else { &LIGHT }
}

// ------------------------------------------------------------------ surfaces

/// Selection, links, the active tab, drop markers.
pub const ACCENT: Color32 = Color32::from_rgb(56, 132, 230);
/// Darkens whatever is under it: a layer being dragged, the viewport during a file drop.
pub const SHADE: Color32 = Color32::from_black_alpha(120);
/// The corners drawn round each tile being rendered.
pub const TILE_MARKER: Color32 = Color32::from_gray(150);
pub const TILE_MARKER_WIDTH: f32 = 2.0;

// ------------------------------------------------------------------ the same in both themes

/// Hints drawn over the 3D view.
pub const TEXT_ON_VIEWPORT: Color32 = Color32::from_rgba_premultiplied(170, 170, 170, 170); // white, 2/3 opaque

/// Text on an accent fill or over a darkened area.
pub const TEXT_ON_DARK: Color32 = Color32::WHITE;

/// The tint that draws an image, or text already given its colour, unchanged.
pub const UNTINTED: Color32 = Color32::WHITE;

/// Stands in for a sky that has no preview picture.
pub const SKY_PLACEHOLDER: Color32 = Color32::from_rgb(90, 140, 210);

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
/// The Preferences window's margin, its page, and its drop-downs.
pub const PREFERENCES_MARGIN: i8 = 22;
pub const PREFERENCES_HEIGHT: f32 = 340.0;
/// The theme cards in Preferences: their drawing, the text under it and their corners.
pub const THEME_PICTURE_HEIGHT: f32 = 92.0;
pub const THEME_LABEL_HEIGHT: f32 = 46.0;
pub const THEME_CARD_RADIUS: u8 = 6;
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

/// Applies the look to egui's own widgets, in both themes.
pub fn apply(ctx: &egui::Context) {
    ctx.all_styles_mut(|s| {
        s.spacing.item_spacing = vec2(6.0, 5.0);
        s.spacing.button_padding = vec2(8.0, 3.0);
    });
    for (theme, mut v, c) in [
        (egui::Theme::Dark, egui::Visuals::dark(), &DARK),
        (egui::Theme::Light, egui::Visuals::light(), &LIGHT),
    ] {
        v.panel_fill = c.panel;
        v.window_fill = c.window;
        v.extreme_bg_color = c.field;
        v.faint_bg_color = c.faint;
        v.selection.bg_fill = ACCENT;
        v.selection.stroke = Stroke::new(1.0, TEXT_ON_DARK);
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
        v.widgets.inactive.weak_bg_fill = c.widget;
        v.widgets.inactive.bg_fill = c.widget;
        v.widgets.hovered.weak_bg_fill = c.widget_hover;
        v.widgets.active.weak_bg_fill = c.widget_active;
        v.widgets.noninteractive.bg_stroke = Stroke::new(1.0, c.widget_border);
        ctx.set_visuals_of(theme, v);
    }
}

/// The Terrain Editor: its height map's side, the width of the tools beside it, where it first
/// opens, and the tint over clipped ground.
pub const TERRAIN_CANVAS: f32 = 320.0;
pub const TERRAIN_TOOLS_WIDTH: f32 = 250.0;
pub const TERRAIN_EDITOR_AT: egui::Pos2 = egui::pos2(8.0, 40.0);
pub const TERRAIN_CLIPPED: Color32 = Color32::from_rgb(120, 40, 40);

/// The frame of a side panel: its background, no margin (content adds its own padding).
pub fn panel_frame(visuals: &egui::Visuals) -> egui::Frame {
    egui::Frame::NONE
        .fill(colors(visuals).panel)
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
    fn text_reads_against_every_surface_in_both_themes() {
        for c in [&DARK, &LIGHT] {
            let surfaces = [
                c.panel,
                c.window,
                c.field,
                c.header,
                c.well,
                c.row_hover,
                c.row_selected,
            ];
            for bg in surfaces {
                let apart = |text| (lum(text) - lum(bg)).abs();
                assert!(apart(c.text) > 120.0, "text on {bg:?}");
                assert!(apart(c.text_muted) > 90.0, "muted text on {bg:?}");
                assert!(apart(c.text_faint) > 30.0, "faint text on {bg:?}");
            }
        }
    }

    #[test]
    fn emphasis_runs_strong_to_faint() {
        // Against the panel: further from it is stronger.
        for c in [&DARK, &LIGHT] {
            let out = |x| (lum(x) - lum(c.panel)).abs();
            assert!(out(c.text_strong) > out(c.text));
            assert!(out(c.text) > out(c.text_muted));
            assert!(out(c.text_muted) > out(c.text_faint));
            assert!(out(c.icon_hover) > out(c.icon) && out(c.icon) > out(c.icon_dim));
            assert!(out(c.widget_active) > out(c.widget_hover));
            assert!(out(c.widget_hover) > out(c.widget));
            assert!(out(c.row_hover) > 0.0, "hover sets a row off the panel");
        }
    }

    #[test]
    fn each_theme_gets_its_own_colours() {
        let ctx = egui::Context::default();
        apply(&ctx);
        for (theme, palette) in [(egui::Theme::Dark, &DARK), (egui::Theme::Light, &LIGHT)] {
            let visuals = ctx.style_of(theme).visuals.clone();
            assert_eq!(visuals.panel_fill, palette.panel);
            assert_eq!(colors(&visuals).panel, palette.panel);
            assert_eq!(panel_frame(&visuals).fill, palette.panel);
        }
    }
}
