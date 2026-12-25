//! The Library panel: shapes, models and terrains to add to the scene, materials to put on the
//! selected object, and skies.

use eframe::egui::{self, Rect, Sense, Stroke, vec2};

use super::*;
use vybe_core::names::{meaningful, preset_label};
use vybe_formats::material::MaterialPreset;
use vybe_formats::sky::SkyPreset;

impl App {
    pub(crate) fn library_panel(&mut self, ui: &mut egui::Ui) {
        header(ui, "Library", |_| {});
        padded(ui, |ui| {
            ui.horizontal(|ui| {
                for (t, label) in [
                    (Tab::Shapes, "Shapes"),
                    (Tab::Models, "Models"),
                    (Tab::Terrains, "Terrains"),
                    (Tab::Materials, "Materials"),
                    (Tab::Skies, "Skies"),
                ] {
                    ui.selectable_value(&mut self.ui_state.tab, t, label);
                }
            });
            ui.add_space(theme::SPACE_S);
            if self.ui_state.tab == Tab::Shapes {
                self.shapes_tab(ui);
                return;
            }
            let no_presets = match self.ui_state.tab {
                Tab::Skies => self.library.skies.is_empty(),
                Tab::Materials => self.library.materials.is_empty(),
                _ => false,
            };
            if !self.library.has_data() || no_presets {
                ui.add_space(theme::SPACE_L);
                ui.label(
                    "No Bryce library yet. If you own the Bryce 3D CD, import its skies, \
                     materials, models and terrains from the disc or a disc image of it.",
                );
                ui.add_space(theme::SPACE_S);
                if ui
                    .add(egui::Button::new("Import Bryce 3D CD…").fill(theme::ACCENT))
                    .clicked()
                {
                    self.open_disc_import(ui.ctx());
                }
                ui.add_space(theme::SPACE_M);
                ui.weak("You can still drop your own OBJ, DXF or TIFF files onto the window.");
                return;
            }
            ui.add(
                egui::TextEdit::singleline(&mut self.ui_state.search)
                    .hint_text("Search…")
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(theme::SPACE_S);
            let needle = self.ui_state.search.to_lowercase();
            match self.ui_state.tab {
                Tab::Skies => self.skies_tab(ui, &needle),
                Tab::Materials => self.materials_tab(ui, &needle),
                Tab::Models => self.assets_tab(ui, &needle, AssetKind::Model),
                Tab::Terrains => self.assets_tab(ui, &needle, AssetKind::Terrain),
                Tab::Shapes => {}
            }
        });
    }

    fn shapes_tab(&mut self, ui: &mut egui::Ui) {
        ui.weak("Click a shape to add it as a new layer.");
        ui.add_space(theme::SPACE_S);
        let mut add = None;
        if self.library.shape_thumbs.is_empty() {
            self.library.shape_thumbs = shape_thumbnails(ui.ctx());
        }
        let (cols, cell) = grid_cells(ui.available_width());
        for (row, chunk) in Primitive::ALL.chunks(cols).enumerate() {
            ui.horizontal(|ui| {
                for (j, &p) in chunk.iter().enumerate() {
                    let pic = self
                        .library
                        .shape_thumbs
                        .get(row * cols + j)
                        .map(TileImage::Shape);
                    let resp =
                        thumb_tile(ui, cell, pic.unwrap_or(TileImage::Loading), Some(p.name()));
                    if resp
                        .on_hover_text(format!("Add a {}", p.name().to_lowercase()))
                        .clicked()
                    {
                        add = Some(p);
                    }
                }
            });
            ui.add_space(theme::SPACE_XS);
        }
        if let Some(p) = add {
            self.add_primitive(p);
        }
        ui.add_space(theme::SPACE_M);
        ui.strong("Infinite planes");
        ui.add_space(theme::SPACE_XS);
        if self.library.plane_thumbs.is_empty() {
            self.library.plane_thumbs = plane_thumbnails(ui.ctx());
        }
        let mut plane = None;
        for (row, chunk) in PlaneKind::ALL.chunks(cols).enumerate() {
            ui.horizontal(|ui| {
                for (j, &k) in chunk.iter().enumerate() {
                    let pic = self
                        .library
                        .plane_thumbs
                        .get(row * cols + j)
                        .map_or(TileImage::Loading, TileImage::Ready);
                    let label = k.name().trim_end_matches(" plane");
                    if thumb_tile(ui, cell, pic, Some(label))
                        .on_hover_text(k.description())
                        .clicked()
                    {
                        plane = Some(k);
                    }
                }
            });
            ui.add_space(theme::SPACE_XS);
        }
        if let Some(k) = plane {
            self.add_plane(k);
        }
        ui.add_space(theme::SPACE_L);
        ui.weak("Import your own: drop OBJ, DXF (3DFACE) or greyscale TIFF terrain files onto the window.");
    }

    fn assets_tab(&mut self, ui: &mut egui::Ui, needle: &str, kind: AssetKind) {
        let paths = self
            .library
            .assets
            .iter()
            .filter(|a| a.kind == kind)
            .map(|a| a.path.clone())
            .collect();
        let thumbs = match kind {
            AssetKind::Model => &mut self.library.model_thumbs,
            AssetKind::Terrain => &mut self.library.terrain_thumbs,
        };
        thumbs.start(ui.ctx(), paths);
        let mut add = None;
        let mut model = None;
        if kind == AssetKind::Terrain && ui.button("New terrain").clicked() {
            self.add_new_terrain();
        }
        egui::ScrollArea::vertical()
            .id_salt(kind)
            .auto_shrink(false)
            .show(ui, |ui| {
                model = self.library_models(ui, needle, kind == AssetKind::Terrain);
                let items: Vec<_> = self
                    .library
                    .assets
                    .iter()
                    .filter(|a| {
                        a.kind == kind
                            && (needle.is_empty() || a.name.to_lowercase().contains(needle))
                    })
                    .collect();
                let in_libraries = self.library.models.iter().any(|l| {
                    l.presets.iter().any(|p| {
                        p.terrain == (kind == AssetKind::Terrain)
                            && (needle.is_empty() || p.name.to_lowercase().contains(needle))
                    })
                });
                if items.is_empty() && !in_libraries {
                    ui.weak("Nothing matches.");
                }
                let (cols, cell) = grid_cells(ui.available_width());
                for group in items.chunk_by(|a, b| a.group == b.group) {
                    ui.add_space(theme::SPACE_S);
                    ui.strong(&group[0].group);
                    for row in group.chunks(cols) {
                        ui.horizontal(|ui| {
                            for a in row {
                                let thumbs = match kind {
                                    AssetKind::Model => &mut self.library.model_thumbs,
                                    AssetKind::Terrain => &mut self.library.terrain_thumbs,
                                };
                                let pic = match thumbs.get(&a.path) {
                                    Thumb::Loading => TileImage::Loading,
                                    Thumb::Failed => TileImage::Failed,
                                    Thumb::Ready(t) => TileImage::Shape(t),
                                };
                                let name = meaningful(&a.name).unwrap_or_default();
                                // Names show on hover only: the CD's file names are often cryptic.
                                let resp = thumb_tile(ui, cell, pic, None);
                                if resp
                                    .on_hover_ui(|ui| preview_tooltip(ui, thumbs, &a.path, name))
                                    .clicked()
                                {
                                    add = Some(a.path.clone());
                                }
                            }
                        });
                        ui.add_space(theme::SPACE_XS);
                    }
                }
            });
        if let Some(p) = add {
            self.add_file_in_background(ui.ctx(), &p);
        }
        if let Some((l, i)) = model {
            self.add_library_model(ui.ctx(), l, i);
        }
    }

    /// The models (or the terrains) of the CD's object libraries, under each library's name,
    /// with Bryce's pictures. Returns the (library, model) clicked.
    fn library_models(
        &mut self,
        ui: &mut egui::Ui,
        needle: &str,
        terrain: bool,
    ) -> Option<(usize, usize)> {
        let mut clicked = None;
        let (cols, cell) = grid_cells(ui.available_width());
        for (li, lib) in self.library.models.iter().enumerate() {
            let found: Vec<usize> = (0..lib.presets.len())
                .filter(|&i| {
                    let p = &lib.presets[i];
                    p.terrain == terrain
                        && (needle.is_empty() || p.name.to_lowercase().contains(needle))
                })
                .collect();
            if found.is_empty() {
                continue;
            }
            ui.add_space(theme::SPACE_S);
            ui.strong(&lib.name);
            for row in found.chunks(cols) {
                ui.horizontal(|ui| {
                    for &i in row {
                        let pic = preset_thumb(&self.library.library_model_thumbs, (li, i))
                            .map_or(TileImage::Failed, TileImage::Ready);
                        if thumb_tile(ui, cell, pic, None)
                            .on_hover_text(&lib.presets[i].name)
                            .clicked()
                        {
                            clicked = Some((li, i));
                        }
                    }
                });
                ui.add_space(theme::SPACE_XS);
            }
        }
        clicked
    }

    /// Bryce's sky presets; clicking one makes it the scene's sky.
    fn skies_tab(&mut self, ui: &mut egui::Ui, needle: &str) {
        let current = self
            .doc
            .scene
            .sky
            .as_ref()
            .and_then(|c| c.preset.as_ref())
            .and_then(|p| self.library.find_preset(p));
        let clicked = preset_grid(
            ui,
            &self.library.skies,
            &self.library.sky_thumbs,
            PresetGrid {
                id: "skies",
                section: |_| (0, ""),
                aspect: theme::SKY_PREVIEW_ASPECT,
                current,
                needle,
                fallback: |p: &SkyPreset| p.sky.horizon_color.0,
                hover: |p: &SkyPreset| p.sky.mode().name().to_owned(),
                note: |_| None,
            },
        );
        if let Some((l, i)) = clicked {
            self.select_sky(l, i);
            self.doc.scene.selected = None;
            self.ui_state.sky_selected = true;
        }
    }

    /// Bryce's material presets; clicking one puts it on the selected object.
    fn materials_tab(&mut self, ui: &mut egui::Ui, needle: &str) {
        let target = self.doc.scene.selected_object();
        let current = target
            .and_then(|o| o.material.preset.as_ref())
            .and_then(|p| self.library.find_material(p));
        match target {
            Some(o) if o.locked => ui.weak(format!("{} is locked.", o.name)),
            Some(o) => ui.weak(format!("Click a material to put it on {}.", o.name)),
            None => ui.weak("Select an object, then click a material to put it on."),
        };
        ui.add_space(theme::SPACE_S);
        let clicked = preset_grid(
            ui,
            &self.library.materials,
            &self.library.material_thumbs,
            PresetGrid {
                id: "materials",
                section: material_section,
                aspect: 1.0,
                current,
                needle,
                fallback: |p: &MaterialPreset| p.material.diffuse_color.color.0,
                hover: |_: &MaterialPreset| String::new(),
                note: crate::library::material_library_note,
            },
        );
        if let Some((l, i)) = clicked
            && !self.apply_material(l, i)
        {
            self.ui_state.status = "Select an unlocked object to give it a material".into();
        }
    }
}

/// How [`preset_grid`] shows one kind of preset.
struct PresetGrid<'a, P> {
    /// Keeps this grid's scroll position and groups apart from other grids'.
    id: &'static str,
    /// Width over height of the thumbnails.
    aspect: f32,
    /// The preset in use, outlined.
    current: Option<(usize, usize)>,
    /// Lower-case search text; empty shows everything.
    needle: &'a str,
    /// The colour shown for a preset without a thumbnail.
    fallback: fn(&P) -> [f32; 3],
    /// A second line for the tooltip.
    hover: fn(&P) -> String,
    /// Which of our headings a library goes under (by library name): position and title. An
    /// empty title has no heading.
    section: fn(&str) -> (usize, &'static str),
    /// A note for the tooltips of a library's presets (where they belong).
    note: fn(&PresetLibrary<P>) -> Option<&'static str>,
}

/// The headings of the Materials tab, in order, with the words in a library's name that put it
/// there. The first match wins; a library matching none goes under the last.
const MATERIAL_SECTIONS: [(&str, &[&str]); 8] = [
    ("Metal", &["metal"]),
    ("Glass & water", &["glass", "water", "liquid"]),
    ("Rock & ground", &["rock", "stone", "sand", "terrain"]),
    ("Nature", &["flower", "foliage", "tree", "ice", "snow"]),
    ("Sky & clouds", &["cloud", "fog", "rainbow", "volume"]),
    ("Space", &["planet"]),
    (
        "Abstract & effects",
        &["abstract", "complex", "effect", "wild"],
    ),
    ("Other", &[]),
];

fn material_section(library: &str) -> (usize, &'static str) {
    let name = library.to_lowercase();
    let i = MATERIAL_SECTIONS
        .iter()
        .position(|(_, words)| words.iter().any(|w| name.contains(w)))
        .unwrap_or(MATERIAL_SECTIONS.len() - 1);
    (i, MATERIAL_SECTIONS[i].0)
}

/// The presets whose names hold `needle`, as (library, preset) under each heading that has any.
fn sections<P: Preset>(
    libraries: &[PresetLibrary<P>],
    needle: &str,
    section: fn(&str) -> (usize, &'static str),
) -> Vec<(&'static str, Vec<(usize, usize)>)> {
    let mut found = std::collections::BTreeMap::new();
    for (li, lib) in libraries.iter().enumerate() {
        for (pi, p) in lib.presets.iter().enumerate() {
            if needle.is_empty() || p.name().to_lowercase().contains(needle) {
                found
                    .entry(section(&lib.name))
                    .or_insert_with(Vec::new)
                    .push((li, pi));
            }
        }
    }
    found.into_iter().map(|((_, t), v)| (t, v)).collect()
}

/// Bryce's own preset thumbnails in a grid under our headings, all open, with buttons to jump
/// between them. No captions: many of the CD's preset names are placeholders or typos, so names
/// show on hover. Returns the (library, preset) clicked.
fn preset_grid<P: Preset>(
    ui: &mut egui::Ui,
    libraries: &[PresetLibrary<P>],
    thumbs: &PresetThumbs,
    g: PresetGrid<'_, P>,
) -> Option<(usize, usize)> {
    let mut clicked = None;
    let sections = sections(libraries, g.needle, g.section);
    let mut jump = None;
    if sections.len() > 1 {
        ui.horizontal_wrapped(|ui| {
            for &(title, _) in &sections {
                if ui.small_button(title).clicked() {
                    jump = Some(title);
                }
            }
        });
        ui.add_space(theme::SPACE_S);
    }
    // Each tab keeps its own scroll position.
    egui::ScrollArea::vertical()
        .id_salt(g.id)
        .auto_shrink(false)
        .show(ui, |ui| {
            if sections.is_empty() {
                ui.weak("Nothing matches.");
            }
            for (title, presets) in &sections {
                if !title.is_empty() {
                    ui.add_space(theme::SPACE_S);
                    let heading = ui.strong(*title);
                    if jump == Some(*title) {
                        heading.scroll_to_me(Some(egui::Align::TOP));
                    }
                }
                // Room is left for the scroll bar, or the resizable panel keeps growing.
                let avail = ui.available_width() - 1.0;
                let cols = ((avail + theme::PRESET_GAP) / theme::PRESET_MIN_WIDTH)
                    .floor()
                    .max(1.0) as usize;
                let cell_w =
                    ((avail - theme::PRESET_GAP * (cols - 1) as f32) / cols as f32).floor();
                let img = vec2(cell_w, cell_w / g.aspect);
                for (row, chunk) in presets.chunks(cols).enumerate() {
                    ui.horizontal(|ui| {
                        for (column, &(li, pi)) in chunk.iter().enumerate() {
                            let lib = &libraries[li];
                            let p = &lib.presets[pi];
                            // A preset without a real name is numbered within its heading.
                            let heading = if title.is_empty() { "Sky" } else { title };
                            let label = preset_label(heading, row * cols + column, p.name());
                            let (rect, resp) =
                                ui.allocate_exact_size(vec2(cell_w, img.y + 2.0), Sense::click());
                            let pic = Rect::from_min_size(rect.min, img);
                            let painter = ui.painter();
                            match preset_thumb(thumbs, (li, pi)) {
                                Some(t) => {
                                    painter.image(t.id(), pic, FULL_UV, theme::UNTINTED);
                                }
                                None => {
                                    painter.rect_filled(
                                        pic,
                                        theme::RADIUS_SMALL,
                                        color32((g.fallback)(p)),
                                    );
                                }
                            }
                            let selected = g.current == Some((li, pi));
                            let outline = if selected {
                                Stroke::new(2.0, theme::ACCENT)
                            } else if resp.hovered() {
                                Stroke::new(1.0, theme::colors(ui.visuals()).outline_hover)
                            } else {
                                Stroke::new(1.0, theme::colors(ui.visuals()).outline)
                            };
                            painter.rect_stroke(
                                pic,
                                theme::RADIUS_SMALL,
                                outline,
                                egui::StrokeKind::Inside,
                            );
                            let mut tip = label;
                            let more = (g.hover)(p);
                            for line in [more.as_str(), (g.note)(lib).unwrap_or_default()] {
                                if !line.is_empty() {
                                    tip = format!("{tip}\n{line}");
                                }
                            }
                            if resp.on_hover_text(tip).clicked() {
                                clicked = Some((li, pi));
                            }
                        }
                    });
                    ui.add_space(theme::SPACE_XS);
                }
            }
        });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::MaterialLibrary;

    fn library(name: &str, presets: &[&str]) -> MaterialLibrary {
        PresetLibrary {
            file: Default::default(),
            name: name.into(),
            presets: presets
                .iter()
                .enumerate()
                .map(|(i, &n)| MaterialPreset {
                    id: i as u32,
                    name: n.into(),
                    material: Default::default(),
                    preview: None,
                    textures: Vec::new(),
                    pictures: Vec::new(),
                })
                .collect(),
        }
    }

    #[test]
    fn libraries_go_under_our_headings() {
        for (name, heading) in [
            ("Extra Metal 2", "Metal"),
            ("Waters&Liquids", "Glass & water"),
            ("Extra Rocks & Stones", "Rock & ground"),
            ("Planes&Terrains", "Rock & ground"),
            ("Ice & Snow", "Nature"),
            ("Clouds&Fogs", "Sky & clouds"),
            ("Planets", "Space"),
            ("Complex fx", "Abstract & effects"),
            ("Brian's", "Other"),
        ] {
            assert_eq!(material_section(name).1, heading, "{name}");
        }
    }

    #[test]
    fn headings_merge_libraries_keep_their_order_and_follow_the_search() {
        let libs = [
            library("Random", &["dull"]),
            library("Metals", &["gold", "tin"]),
            library("Metal Plates", &["old gold"]),
            library("Glasses", &[]),
        ];
        assert_eq!(
            sections(&libs, "", material_section),
            [
                ("Metal", vec![(1, 0), (1, 1), (2, 0)]),
                ("Other", vec![(0, 0)])
            ]
        );
        assert_eq!(
            sections(&libs, "gold", material_section),
            [("Metal", vec![(1, 0), (2, 0)])]
        );
        assert!(sections(&libs, "zzz", material_section).is_empty());
    }
}
