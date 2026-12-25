//! Choosing the theme by picture: a card each for System, Dark and Light, with a small
//! drawing of the editor in that theme's colours.

use eframe::egui::{self, Color32, CornerRadius, Rect, Stroke, StrokeKind, pos2, vec2};

use crate::settings::ThemeChoice;
use crate::ui::theme::{self, DARK, LIGHT, Palette};

const CARDS: [(ThemeChoice, &str, &str); 3] = [
    (ThemeChoice::System, "System", "Follows your desktop"),
    (ThemeChoice::Dark, "Dark", "Easy on the eyes"),
    (ThemeChoice::Light, "Light", "Bright and clear"),
];

/// The cards, side by side across the width there is. Clicking one chooses it.
pub(super) fn theme_picker(ui: &mut egui::Ui, choice: &mut ThemeChoice) {
    let gaps = theme::SPACE_L * (CARDS.len() - 1) as f32;
    let width = ((ui.available_width() - gaps) / CARDS.len() as f32).floor();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = theme::SPACE_L;
        for (value, name, about) in CARDS {
            if card(ui, width, value, name, about, *choice == value).clicked() {
                *choice = value;
            }
        }
    });
}

fn card(
    ui: &mut egui::Ui,
    width: f32,
    value: ThemeChoice,
    name: &str,
    about: &str,
    chosen: bool,
) -> egui::Response {
    let size = vec2(
        width,
        theme::THEME_PICTURE_HEIGHT + theme::THEME_LABEL_HEIGHT,
    );
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    response
        .widget_info(|| egui::WidgetInfo::selected(egui::Role::RadioButton, true, chosen, name));
    let c = theme::colors(ui.visuals());
    let p = ui.painter();
    let radius = CornerRadius::same(theme::THEME_CARD_RADIUS);

    let picture = Rect::from_min_size(rect.min, vec2(width, theme::THEME_PICTURE_HEIGHT));
    let picture = picture.shrink(1.0);
    match value {
        ThemeChoice::Dark => editor_drawing(p, picture, &DARK),
        ThemeChoice::Light => editor_drawing(p, picture, &LIGHT),
        // Half and half.
        ThemeChoice::System => {
            let (mut left, mut right) = (picture, picture);
            left.max.x = picture.center().x;
            right.min.x = picture.center().x;
            editor_drawing(&p.with_clip_rect(left), picture, &DARK);
            editor_drawing(&p.with_clip_rect(right), picture, &LIGHT);
        }
    }
    p.hline(
        rect.x_range(),
        picture.bottom() + 1.0,
        (1.0, c.widget_border),
    );

    let dot = pos2(rect.left() + 14.0, picture.bottom() + 16.0);
    p.circle(dot, 6.0, c.field, Stroke::new(1.0, c.icon_dim));
    if chosen {
        p.circle(dot, 6.0, theme::ACCENT, Stroke::NONE);
        p.circle_filled(dot, 2.5, theme::TEXT_ON_DARK);
    }
    let font = egui::FontId::proportional;
    p.text(
        dot + vec2(12.0, 0.0),
        egui::Align2::LEFT_CENTER,
        name,
        font(theme::FONT_ROW),
        c.text_strong,
    );
    p.text(
        pos2(rect.left() + 8.0, dot.y + 18.0),
        egui::Align2::LEFT_CENTER,
        about,
        font(theme::FONT_CAPTION),
        c.text_muted,
    );

    let border = if chosen {
        Stroke::new(2.0, theme::ACCENT)
    } else if response.hovered() || response.has_focus() {
        Stroke::new(1.0, c.outline_hover)
    } else {
        Stroke::new(1.0, c.widget_border)
    };
    p.rect_stroke(rect, radius, border, StrokeKind::Inside);
    response
}

/// The editor in miniature, filling `area`: menu bar, library, viewport and layers.
fn editor_drawing(p: &egui::Painter, area: Rect, c: &Palette) {
    let fill = |rect: Rect, color: Color32| {
        p.rect_filled(rect, 1.0, color);
    };
    let at = |x: f32, y: f32, w: f32, h: f32| {
        let size = area.size();
        Rect::from_min_size(area.min + vec2(x, y) * size, vec2(w, h) * size)
    };
    fill(area, c.panel);
    // Menu bar.
    fill(at(0.0, 0.0, 1.0, 0.13), c.header);
    fill(at(0.04, 0.045, 0.09, 0.04), theme::ACCENT);
    for i in 0..3 {
        fill(at(0.17 + 0.11 * i as f32, 0.045, 0.07, 0.04), c.icon_dim);
    }
    // Library tiles.
    for row in 0..3 {
        for column in 0..2 {
            let (x, y) = (0.04 + 0.11 * column as f32, 0.2 + 0.19 * row as f32);
            fill(at(x, y, 0.09, 0.15), c.well);
        }
    }
    // Viewport: sky over ground.
    let sky = Color32::from_rgb(98, 148, 220);
    let ground = Color32::from_rgb(112, 112, 118);
    fill(at(0.27, 0.13, 0.45, 0.45), sky);
    fill(at(0.27, 0.58, 0.45, 0.42), ground);
    // Layers, with one selected.
    fill(at(0.76, 0.2, 0.14, 0.04), c.text_muted);
    fill(at(0.74, 0.32, 0.23, 0.13), c.row_selected);
    fill(at(0.77, 0.365, 0.15, 0.04), c.text_strong);
    for i in 0..2 {
        fill(at(0.77, 0.52 + 0.14 * i as f32, 0.17, 0.04), c.text_faint);
    }
}
