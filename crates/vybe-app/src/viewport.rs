//! The 3D viewport: mouse interaction (orbit, pan, zoom, pick and drag objects) and turning the
//! document into a [`renderer::Frame`] for the GPU preview.

use eframe::egui;
use glam::camera::rh::{proj::directx as proj, view::look_at_mat4};
use glam::{Mat4, Vec3};
use vybe_core::camera::Camera;
use vybe_core::scene::ObjectId;
use vybe_formats::Rgb;

use crate::app::App;
use vybe_render::mapping::PictureFrame;

use crate::renderer;
use crate::ui::theme;

/// How mouse movement maps onto the camera and objects.
mod controls {
    /// Orbit: radians of turn per pixel dragged, sideways and up/down.
    pub const ORBIT_YAW: f32 = 0.006;
    pub const ORBIT_PITCH: f32 = 0.005;
    /// Pan: world units per pixel, as a fraction of the camera's distance (so a drag moves the
    /// scene about as far as the pointer at any zoom).
    pub const PAN: f32 = 0.0015;
    /// Arrow keys: orbit in radians a second, and pan as a fraction of the camera's distance
    /// a second.
    pub const KEY_ORBIT: f32 = 1.5;
    pub const KEY_PAN: f32 = 0.8;
    /// The most time one frame of a held key counts for, so a stall doesn't fling the view.
    pub const KEY_MAX_STEP: f32 = 0.1;
    /// Zoom: fraction of the distance per point of scrolling.
    pub const ZOOM: f32 = 0.0015;
    /// Shift-drag: height change per pixel, as a fraction of the camera's distance.
    pub const LIFT: f32 = 0.003;
    /// A horizontal drag follows the pointer only this far away; beyond it the object would
    /// leap off towards the horizon.
    pub const MAX_DRAG_REACH: f32 = 20_000.0;
}

/// What a drag in the viewport does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DragAction {
    /// Turn the camera around its target.
    Orbit,
    /// Slide the camera across the view.
    Pan,
    /// Move the object under the pointer (Shift: up and down).
    MoveObject,
}

/// Decides what a drag does. `hand` is the Hand tool: Ctrl (⌘ on a Mac) or Space held, which
/// pans with any button. Ctrl is what works on a laptop: touchpads ignore movement while an
/// ordinary key like Space is held ("disable while typing"), but not while a modifier is. The
/// right or middle button pans too. Otherwise a drag moves the object it starts on, or orbits
/// from empty space.
pub fn drag_action(button: egui::PointerButton, hand: bool, on_object: bool) -> DragAction {
    use egui::PointerButton::*;
    match button {
        _ if hand => DragAction::Pan,
        Secondary | Middle => DragAction::Pan,
        _ if on_object => DragAction::MoveObject,
        _ => DragAction::Orbit,
    }
}

/// Moves the camera for held arrow keys over `dt` seconds. `keys` is (right − left, up − down):
/// the camera goes the way the arrow points, round its target, or sliding over the ground when
/// `pan` (up is forwards). With `lift`, up and down change its height instead.
fn arrow_move(camera: &mut Camera, keys: (f32, f32), pan: bool, lift: bool, dt: f32) {
    let dt = dt.clamp(0.0, controls::KEY_MAX_STEP);
    let (x, mut y) = (keys.0 * dt, keys.1 * dt);
    if lift {
        camera.lift(y * camera.distance * controls::KEY_PAN);
        y = 0.0;
    }
    if pan {
        let step = camera.distance * controls::KEY_PAN;
        camera.pan(x * step, y * step);
    } else {
        camera.orbit(x * controls::KEY_ORBIT, y * controls::KEY_ORBIT);
    }
}

/// The near clipping plane, in world units.
const NEAR_PLANE: f32 = 0.1;
/// Shadows of a low sun are cast at least this steeply (sun elevation as a direction's y), so
/// the shadow map doesn't have to stretch to the horizon.
const MIN_SHADOW_ELEVATION: f32 = 0.25;
/// The viewport's sun when the scene's is switched off: lamps are only drawn by the ray tracer,
/// so without this there'd be nothing to see the scene by.
const FILL_SUN: f32 = 0.6;

fn viewport_sun(intensity: f32) -> f32 {
    if intensity > 0.0 { intensity } else { FILL_SUN }
}

/// What to draw besides the scene itself.
#[derive(Clone, Copy)]
pub struct View {
    pub grid: bool,
    pub shadows: bool,
    /// Highlight the selected layer.
    pub selection: bool,
}

/// An in-progress viewport drag of an object.
pub struct Grab {
    object: ObjectId,
    /// Offset from the grab point to the object's origin.
    offset: Vec3,
    /// Height of the grab point: horizontal drags slide along this plane.
    plane_y: f32,
    /// Shift was held: drag up and down instead.
    vertical: bool,
    start_y: f32,
    start_pointer_y: f32,
}

impl Grab {
    /// Where the object goes with the pointer at screen height `pointer_y` and the world ray
    /// `(o, d)` under it. `pos` is its current position; `distance` the camera's, which scales
    /// vertical drags so they feel the same at any zoom.
    fn moved(&self, pos: Vec3, (o, d): (Vec3, Vec3), pointer_y: f32, distance: f32) -> Vec3 {
        if self.vertical {
            let y = self.start_y + (self.start_pointer_y - pointer_y) * distance * controls::LIFT;
            return Vec3::new(pos.x, y, pos.z);
        }
        if d.y.abs() <= 1e-4 {
            return pos; // Looking along the plane: no sensible point to follow.
        }
        let t = (self.plane_y - o.y) / d.y;
        if !(t > 0.0 && t < controls::MAX_DRAG_REACH) {
            return pos;
        }
        let hit = o + d * t;
        Vec3::new(hit.x + self.offset.x, pos.y, hit.z + self.offset.z)
    }
}

/// The object's picture and how it lies on it, as the viewport draws it.
fn draw_picture(o: &vybe_core::scene::Object) -> Option<renderer::DrawPicture> {
    let u = o.material.picture_use()?;
    let t = &u.picture.texture;
    let shape = match o.source {
        vybe_core::scene::Source::Primitive(p) => Some(p),
        _ => None,
    };
    let frame = PictureFrame::new(
        t.mapping,
        t.scale,
        t.offset,
        shape,
        (o.mesh.min, o.mesh.max),
        o.scale,
        o.is_infinite(),
    )
    .mirrored(t.mirrored);
    Some(renderer::DrawPicture {
        image: u.picture.image.clone(),
        frame,
        diffuse: u.diffuse,
        ambient: u.ambient,
        transparency: u.transparency,
    })
}

/// A point of the viewport in normalised device coordinates (x, y in -1..1, y up), and the
/// viewport's aspect ratio.
fn ndc(rect: egui::Rect, p: egui::Pos2) -> (f32, f32, f32) {
    let x = (p.x - rect.left()) / rect.width().max(1.0) * 2.0 - 1.0;
    let y = 1.0 - (p.y - rect.top()) / rect.height().max(1.0) * 2.0;
    (x, y, rect.width() / rect.height().max(1.0))
}

impl App {
    pub(crate) fn sun_dir(&self) -> Vec3 {
        match &self.doc.scene.sky {
            Some(s) => s.sun_dir(),
            None => vybe_core::scene::SceneSky::new(None, Default::default(), None).sun_dir(),
        }
    }

    /// The light the scene is lit and shadowed by: the sun, or the moon at night.
    fn key_light(&self) -> vybe_core::scene::KeyLight {
        match &self.doc.scene.sky {
            Some(s) => s.key_light(),
            None => vybe_core::scene::SceneSky::new(None, Default::default(), None).key_light(),
        }
    }

    /// An orthographic sun camera covering every object and the shadows they cast on the ground.
    fn light_matrix(&self) -> Mat4 {
        let d = self.key_light().dir;
        let Some((mut lo, mut hi)) = self.doc.scene.visible_bounds() else {
            return Mat4::IDENTITY;
        };
        let reach = hi.y.max(0.0) / d.y.max(MIN_SHADOW_ELEVATION);
        let spread = Vec3::new(reach, 0.0, reach);
        lo = lo.min(Vec3::new(lo.x, 0.0, lo.z)) - spread;
        hi += spread;
        let centre = (lo + hi) * 0.5;
        let r = ((hi - lo).length() * 0.5).max(1.0);
        let up = if d.y.abs() > 0.99 { Vec3::Z } else { Vec3::Y };
        let view = look_at_mat4(centre + d * r * 2.0, centre, up);
        proj::orthographic(-r, r, -r, r, 0.0, r * 4.0) * view
    }

    /// The viewport's frame: `rect` in points, rendered at `ppp` pixels per point.
    pub(crate) fn frame(&self, rect: egui::Rect, ppp: f32) -> renderer::Frame {
        let size = [
            (rect.width() * ppp).round().max(0.0) as u32,
            (rect.height() * ppp).round().max(0.0) as u32,
        ];
        self.frame_sized(
            size,
            View {
                grid: self.settings.show_grid,
                shadows: self.settings.shadows,
                // Thumbnails show the scene, not the selection.
                selection: !self.file.capturing(),
            },
        )
    }

    /// The scene from the current camera, rendered at `size` pixels. A different shape from the
    /// viewport keeps the vertical field of view and shows more or less at the sides.
    pub(crate) fn frame_sized(&self, size: [u32; 2], view: View) -> renderer::Frame {
        let c = &self.doc.camera;
        let aspect = size[0] as f32 / size[1].max(1) as f32;
        let pos = c.position();
        let (fwd, right, up) = c.basis();
        let tan = (c.fov_deg.to_radians() * 0.5).tan();
        // The lens shift slides the picture; the sky's rays start from a forward vector
        // shifted to match.
        let aim = fwd + right * (c.shift.x * tan * aspect) + up * (c.shift.y * tan);
        let view_proj = Mat4::from_translation(-c.shift.extend(0.0))
            * proj::perspective_infinite_reverse(c.fov_deg.to_radians(), aspect, NEAR_PLANE)
            * look_at_mat4(pos, c.target, Vec3::Y);
        let v4 = |v: Vec3, w: f32| [v.x, v.y, v.z, w];
        let sd = self.sun_dir();
        let mut g = renderer::Globals {
            view_proj: view_proj.to_cols_array_2d(),
            light_vp: self.light_matrix().to_cols_array_2d(),
            cam_pos: v4(pos, 0.0),
            cam_fwd: v4(aim, tan),
            cam_right: v4(right, aspect),
            cam_up: v4(up, self.ui_state.time),
            sun_dir: v4(sd, 0.0),
            sun_color: [1.0; 4],
            halo_color: [1.0, 0.9, 0.7, 0.0],
            horizon: [0.75, 0.8, 0.9, 0.0],
            dome: [0.25, 0.45, 0.8, 0.0],
            ambient: [0.5, 0.5, 0.55, 1.0],
            haze: [0.8, 0.85, 0.9, 0.3],
            fog: [1.0, 1.0, 1.0, 0.0],
            clouds: [0.0, 0.3, 1.0, 20.0],
            cumulus: [1.0, 1.0, 1.0, 0.8],
            extra: [
                0.0,
                if view.grid { 1.0 } else { 0.0 },
                if view.shadows { 1.0 } else { 0.0 },
                // The default ground shows unless the scene has a ground plane of its own.
                if self.doc.scene.shows_default_ground() {
                    1.0
                } else {
                    0.0
                },
            ],
            light: [1.0; 4],
            stratus: [1.0, 1.0, 1.0, 1.0],
            wash: [0.0; 4],
            key: [0.0; 4],
        };
        let key = self.key_light();
        g.key = v4(key.dir, viewport_sun(key.intensity));
        g.light = v4(key.color, 0.0);
        if let Some(cur) = &self.doc.scene.sky {
            let s = &cur.sky;
            let rgb = |c: Rgb, w: f64| [c.0[0], c.0[1], c.0[2], w as f32];
            // The same colours and amounts the ray tracer uses, but for the sun's tint on
            // haze and fog.
            let sky = vybe_render::sky::Background::new(cur);
            let c4 = |c: Vec3, w: f32| [c.x, c.y, c.z, w];
            g.sun_color = c4(sky.sun_disc, sky.glow.map_or(0.0, |glow| glow.sun_radius));
            g.halo_color = match sky.glow {
                Some(glow) => c4(glow.color, glow.exponent),
                None => c4(sky.sun_halo, 0.0),
            };
            g.horizon = c4(sky.horizon, 0.0);
            g.dome = c4(sky.zenith, 0.0);
            let off = sky.flat;
            let (cumulus, stratus) = s.cloud_layers();
            let layers = u8::from(cumulus) | (u8::from(stratus) << 1);
            g.stratus = rgb(s.cirrus_color, f64::from(layers));
            g.wash = rgb(s.dome_color, if off { 1.0 } else { 0.0 });
            g.ambient = rgb(s.ambient_color, s.ambient_intensity);
            g.haze = c4(sky.haze, sky.haze_amount);
            g.fog = c4(sky.fog, sky.fog_amount);
            g.clouds = [
                s.cloud_cover as f32,
                s.cloud_frequency as f32,
                s.cloud_amplitude as f32,
                s.cloud_height as f32,
            ];
            g.cumulus = rgb(s.cumulus_color, s.shadow_intensity);
            g.extra[0] = s.fog_height as f32;
        }
        let selection = self
            .doc
            .scene
            .selected
            .map(|id| self.doc.scene.members(id))
            .unwrap_or_default();
        let draws = self
            .doc
            .scene
            .objects
            .iter()
            .filter(|o| drawn(o, selection.contains(&o.id)))
            .map(|o| renderer::Draw {
                mesh: o.mesh.clone(),
                model: o.matrix(),
                shading: o.material.shading(),
                selected: view.selection && selection.contains(&o.id),
                texture: self
                    .library
                    .textures
                    .volume(o.id)
                    .cloned()
                    .zip(o.material.texture_use()),
                picture: draw_picture(o),
                infinite: o.is_infinite(),
                grid: o.plane_kind() == Some(vybe_core::plane::PlaneKind::Ground),
            })
            .collect();
        renderer::Frame {
            globals: g,
            draws,
            size,
        }
    }

    /// Arrow keys orbit the view; with Ctrl (⌘ on a Mac) they pan it over the ground, and
    /// Shift+Up/Down raise and lower it.
    pub(crate) fn arrow_keys(&mut self, ctx: &egui::Context) {
        use egui::Key;
        let (keys, pan, lift, dt) = ctx.input(|i| {
            let held = |k| f32::from(u8::from(i.key_down(k)));
            let keys = (
                held(Key::ArrowRight) - held(Key::ArrowLeft),
                held(Key::ArrowUp) - held(Key::ArrowDown),
            );
            (keys, i.modifiers.command, i.modifiers.shift, i.stable_dt)
        });
        if keys != (0.0, 0.0) {
            let speed = if pan || lift {
                self.settings.pan_speed
            } else {
                self.settings.orbit_factor()
            };
            let keys = (keys.0 * speed, keys.1 * speed);
            arrow_move(&mut self.doc.camera, keys, pan, lift, dt);
            ctx.request_repaint();
        }
    }

    // ------------------------------------------------------------------ viewport

    pub(crate) fn viewport(&mut self, ui: &mut egui::Ui) {
        let rect = ui.available_rect_before_wrap();
        self.ui_state.viewport_rect = rect;
        let resp = ui.allocate_rect(rect, egui::Sense::click_and_drag());
        let pointer = resp.interact_pointer_pos().or(resp.hover_pos());
        let camera = self.doc.camera;
        let ray = |p: egui::Pos2| {
            let (x, y, aspect) = ndc(rect, p);
            camera.ray(x, y, aspect)
        };

        // The Hand tool: Ctrl/⌘, or Space unless someone is typing a space into a text field.
        let typing = ui.ctx().egui_wants_keyboard_input();
        let hand = ui.input(|i| i.modifiers.command || (i.key_down(egui::Key::Space) && !typing));

        if resp.drag_started_by(egui::PointerButton::Primary)
            && let Some(p) = ui.input(|i| i.pointer.press_origin())
        {
            let (o, d) = ray(p);
            let hit = self.doc.scene.pick(o, d);
            if drag_action(egui::PointerButton::Primary, hand, hit.is_some())
                == DragAction::MoveObject
                && let Some((id, t)) = hit
                && let Some(obj) = self.doc.scene.get(id)
            {
                let hit = o + d * t;
                self.ui_state.grab = Some(Grab {
                    object: id,
                    offset: obj.position - hit,
                    plane_y: hit.y,
                    vertical: ui.input(|i| i.modifiers.shift),
                    start_y: obj.position.y,
                    start_pointer_y: p.y,
                });
                self.select_object(Some(id));
            }
        }
        if resp.dragged_by(egui::PointerButton::Primary) {
            let grabbed = self
                .ui_state
                .grab
                .as_ref()
                .zip(pointer)
                .and_then(|(g, p)| Some((g, p, self.doc.scene.get(g.object)?)));
            match grabbed {
                Some((g, p, obj)) => {
                    let by = g.moved(obj.position, ray(p), p.y, camera.distance) - obj.position;
                    let id = obj.id;
                    self.doc.scene.translate(id, by);
                }
                _ if hand => self.pan_by(ui.ctx(), resp.drag_delta()),
                _ => {
                    let d = resp.drag_delta() * self.settings.orbit_factor();
                    self.doc
                        .camera
                        .orbit(-d.x * controls::ORBIT_YAW, d.y * controls::ORBIT_PITCH);
                }
            }
        }
        if resp.drag_stopped() {
            self.ui_state.grab = None;
        }
        if resp.dragged_by(egui::PointerButton::Secondary)
            || resp.dragged_by(egui::PointerButton::Middle)
        {
            self.pan_by(ui.ctx(), resp.drag_delta());
        }
        if hand && (resp.hovered() || resp.dragged()) {
            ui.ctx().set_cursor_icon(if resp.dragged() {
                egui::CursorIcon::Grabbing
            } else {
                egui::CursorIcon::Grab
            });
        }
        // A click with the Hand tool held changes nothing, as in Adobe's apps.
        if resp.clicked()
            && !hand
            && let Some(p) = pointer
        {
            let (o, d) = ray(p);
            let hit = self.doc.scene.pick(o, d).map(|h| h.0);
            self.select_object(hit);
            if hit.is_none() {
                self.ui_state.sky_selected = false;
            }
        }
        if resp.double_clicked() && self.doc.scene.selected.is_some() {
            self.frame_selected();
        }
        if resp.hovered() {
            let scroll = ui.input(|i| i.smooth_scroll_delta.y);
            let zoom = ui.input(|i| i.zoom_delta());
            self.doc.camera.zoom(
                self.settings
                    .zoom_by((1.0 - scroll * controls::ZOOM) / zoom),
            );
        }

        if self.gpu_ok {
            let ppp = ui.ctx().pixels_per_point();
            renderer::paint(ui, rect, self.frame(rect, ppp));
        } else {
            ui.painter()
                .rect_filled(rect, 0.0, theme::colors(ui.visuals()).viewport_empty);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "GPU renderer unavailable",
                egui::FontId::proportional(theme::FONT_NOTICE),
                theme::colors(ui.visuals()).text_muted,
            );
        }
        // A render's finished tiles cover the live view as they arrive.
        if let Some(r) = &self.ui_state.render {
            let painter = ui.painter_at(rect);
            let whole = egui::Rect::from_min_max(egui::Pos2::ZERO, egui::pos2(1.0, 1.0));
            painter.image(r.texture().id(), rect, whole, egui::Color32::WHITE);
            let scale =
                rect.size() / egui::vec2(r.image.width.max(1) as f32, r.image.height.max(1) as f32);
            for t in &r.active {
                let min = rect.min + egui::vec2(t.x as f32, t.y as f32) * scale;
                let size = egui::vec2(t.width as f32, t.height as f32) * scale;
                tile_marker(&painter, egui::Rect::from_min_size(min, size));
            }
        }
        let hint = if self.file.capturing() {
            ""
        } else {
            "Drag or arrows: orbit · Ctrl or right-drag: pan · Shift: up/down · Drag object: move · Scroll: zoom · F: frame"
        };
        ui.painter().text(
            rect.left_bottom() + egui::vec2(10.0, -10.0),
            egui::Align2::LEFT_BOTTOM,
            hint,
            egui::FontId::proportional(theme::FONT_HINT),
            theme::TEXT_ON_VIEWPORT,
        );
        if ui.input(|i| !i.raw.hovered_files.is_empty()) {
            ui.painter().rect_filled(rect, 0.0, theme::SHADE);
            ui.painter().text(
                rect.center(),
                egui::Align2::CENTER_CENTER,
                "Drop to import",
                egui::FontId::proportional(theme::FONT_BANNER),
                theme::TEXT_ON_DARK,
            );
        }
    }
}

impl App {
    /// Pans by a pointer movement in points: the scene follows the pointer at any zoom.
    fn pan_by(&mut self, ctx: &egui::Context, delta: egui::Vec2) {
        let lift = ctx.input(|i| i.modifiers.shift);
        mouse_pan(&mut self.doc.camera, delta * self.settings.pan_speed, lift);
    }
}

/// Brackets the corners of a tile being rendered.
fn tile_marker(painter: &egui::Painter, tile: egui::Rect) {
    let tile = tile.shrink(1.0);
    let arm = tile.width().min(tile.height()) * 0.25;
    let stroke = egui::Stroke::new(theme::TILE_MARKER_WIDTH, theme::TILE_MARKER);
    for (corner, x, y) in [
        (tile.left_top(), arm, arm),
        (tile.right_top(), -arm, arm),
        (tile.left_bottom(), arm, -arm),
        (tile.right_bottom(), -arm, -arm),
    ] {
        painter.line_segment([corner, corner + egui::vec2(x, 0.0)], stroke);
        painter.line_segment([corner, corner + egui::vec2(0.0, y)], stroke);
    }
}

/// Moves the camera for a pan drag of `delta` points, as if the ground were being pulled along:
/// dragging down brings the far side closer. With `lift`, up and down change the height.
fn mouse_pan(camera: &mut Camera, delta: egui::Vec2, lift: bool) {
    let d = delta * camera.distance * controls::PAN;
    if lift {
        camera.lift(d.y);
        camera.pan(-d.x, 0.0);
    } else {
        camera.pan(-d.x, d.y);
    }
}

/// Whether the live view draws `o`. An object that cuts the ground is all hole in a render, and
/// mostly above ground: it only shows while selected.
fn drawn(o: &vybe_core::scene::Object, selected: bool) -> bool {
    o.visible && (!o.cuts_ground || selected)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::PointerButton::*;

    #[test]
    fn ground_cutting_objects_only_show_when_selected() {
        use vybe_core::mesh::Primitive;
        use vybe_core::scene::Object;
        let mut o = Object::new("pit", Primitive::Cube.mesh(), 1.0);
        assert!(drawn(&o, false));
        o.cuts_ground = true;
        assert!(!drawn(&o, false) && drawn(&o, true));
        o.visible = false;
        assert!(!drawn(&o, true));
    }

    #[test]
    fn a_switched_off_sun_still_lights_the_viewport() {
        assert_eq!(viewport_sun(0.0), FILL_SUN);
        assert_eq!(viewport_sun(1.5), 1.5);
    }

    #[test]
    fn a_pan_drag_slides_over_the_ground_and_shift_lifts() {
        let start = Camera::default();
        let (forward, ..) = start.basis();
        let mut c = start;
        mouse_pan(&mut c, egui::vec2(0.0, 20.0), false);
        assert_eq!(c.target.y, start.target.y);
        assert!((c.target - start.target).dot(forward) > 0.0);
        let mut c = start;
        mouse_pan(&mut c, egui::vec2(0.0, 20.0), true);
        assert!(c.target.y > start.target.y);
        assert_eq!((c.target.x, c.target.z), (start.target.x, start.target.z));
    }

    #[test]
    fn arrows_orbit_and_ctrl_arrows_pan() {
        let start = Camera::default();
        let mut c = start;
        arrow_move(&mut c, (1.0, 0.0), false, false, 0.05);
        assert!(c.yaw > start.yaw && c.target == start.target);
        // Right takes the camera to its own right.
        let (_, right, _) = start.basis();
        assert!((c.position() - start.position()).dot(right) > 0.0);
        let mut c = start;
        arrow_move(&mut c, (0.0, 1.0), false, false, 0.05);
        assert!(c.position().y > start.position().y);
        let mut c = start;
        arrow_move(&mut c, (-1.0, 0.0), true, false, 0.05);
        assert_eq!((c.yaw, c.pitch), (start.yaw, start.pitch));
        assert!((c.target - start.target).dot(right) < 0.0);
        // Ctrl+Up goes forwards, level; Shift+Up goes up, and nothing else.
        let mut c = start;
        arrow_move(&mut c, (0.0, 1.0), true, false, 0.05);
        assert_eq!(c.target.y, start.target.y);
        assert!((c.target - start.target).dot(start.basis().0) > 0.0);
        let mut c = start;
        arrow_move(&mut c, (0.0, 1.0), false, true, 0.05);
        assert!(c.target.y > start.target.y);
        assert_eq!((c.yaw, c.pitch), (start.yaw, start.pitch));
        // A stall counts for no more than a moment.
        let (mut a, mut b) = (start, start);
        arrow_move(&mut a, (1.0, 0.0), false, false, 10.0);
        arrow_move(&mut b, (1.0, 0.0), false, false, controls::KEY_MAX_STEP);
        assert_eq!(a, b);
    }

    #[test]
    fn the_hand_tool_pans_with_any_button() {
        for on_object in [false, true] {
            for button in [Primary, Secondary, Middle] {
                assert_eq!(drag_action(button, true, on_object), DragAction::Pan);
            }
        }
    }

    #[test]
    fn without_space_drags_keep_their_usual_meaning() {
        assert_eq!(drag_action(Primary, false, false), DragAction::Orbit);
        assert_eq!(drag_action(Primary, false, true), DragAction::MoveObject);
        assert_eq!(drag_action(Secondary, false, true), DragAction::Pan);
        assert_eq!(drag_action(Middle, false, false), DragAction::Pan);
    }

    #[test]
    fn ndc_spans_the_viewport() {
        let r = egui::Rect::from_min_size(egui::pos2(100.0, 50.0), egui::vec2(400.0, 200.0));
        assert_eq!(ndc(r, r.center()), (0.0, 0.0, 2.0));
        assert_eq!(ndc(r, r.left_top()), (-1.0, 1.0, 2.0));
        assert_eq!(ndc(r, r.right_bottom()), (1.0, -1.0, 2.0));
        // A collapsed viewport doesn't divide by zero.
        let (x, y, a) = ndc(
            egui::Rect::from_min_size(egui::Pos2::ZERO, egui::Vec2::ZERO),
            egui::Pos2::ZERO,
        );
        assert!(x.is_finite() && y.is_finite() && a.is_finite());
    }

    fn grab(vertical: bool) -> Grab {
        Grab {
            object: ObjectId(1),
            offset: Vec3::new(1.0, 0.0, -1.0),
            plane_y: 2.0,
            vertical,
            start_y: 5.0,
            start_pointer_y: 300.0,
        }
    }

    #[test]
    fn horizontal_drags_follow_the_pointer_on_the_grab_plane() {
        let pos = Vec3::new(0.0, 5.0, 0.0);
        let down = (Vec3::new(10.0, 12.0, 20.0), Vec3::NEG_Y);
        // The ray meets y = 2 at (10, 2, 20); the grab offset is kept, the height isn't touched.
        assert_eq!(
            grab(false).moved(pos, down, 0.0, 100.0),
            Vec3::new(11.0, 5.0, 19.0)
        );
        // Rays along the plane or away from it leave the object where it is.
        assert_eq!(
            grab(false).moved(pos, (Vec3::ZERO, Vec3::X), 0.0, 100.0),
            pos
        );
        assert_eq!(
            grab(false).moved(pos, (Vec3::new(0.0, 12.0, 0.0), Vec3::Y), 0.0, 100.0),
            pos
        );
    }

    #[test]
    fn vertical_drags_raise_with_the_pointer() {
        let pos = Vec3::new(3.0, 5.0, 4.0);
        let any = (Vec3::ZERO, Vec3::NEG_Y);
        let up = grab(true).moved(pos, any, 200.0, 100.0);
        assert_eq!((up.x, up.z), (3.0, 4.0));
        assert!((up.y - 35.0).abs() < 1e-4, "{}", up.y);
        // Zoomed out twice as far: the same pointer move goes twice as high.
        let far = grab(true).moved(pos, any, 200.0, 200.0);
        assert!((far.y - 65.0).abs() < 1e-4, "{}", far.y);
        assert!(
            grab(true).moved(pos, any, 400.0, 100.0).y < 5.0,
            "pointer down lowers it"
        );
    }
}
