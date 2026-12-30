//! The orbit camera: it circles a target point at some distance, never dipping below ground.

use glam::{Vec2, Vec3};

use crate::project::CameraDoc;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    /// Radians around the vertical axis.
    pub yaw: f32,
    /// Radians above the horizon.
    pub pitch: f32,
    pub distance: f32,
    pub target: Vec3,
    /// Vertical field of view.
    pub fov_deg: f32,
    /// Lens shift: the picture is a window moved off the view axis by this much, in normalised
    /// device coordinates (2 = the whole width or height), so verticals stay parallel. Bryce's
    /// camera pan.
    pub shift: Vec2,
    /// Radians the camera leans to the right around its view, so the picture turns the other
    /// way. Bryce's camera bank.
    pub roll: f32,
}

impl Default for Camera {
    fn default() -> Self {
        Self {
            yaw: 0.6,
            pitch: 0.18,
            distance: 120.0,
            target: Vec3::new(0.0, 8.0, 0.0),
            fov_deg: 55.0,
            shift: Vec2::ZERO,
            roll: 0.0,
        }
    }
}

// Framing must land within the distances zooming allows, or the next scroll would jump.
// Checked when compiling.
const _: () = assert!(
    Camera::MIN_DISTANCE <= Camera::MIN_FRAME_DISTANCE
        && Camera::MAX_FRAME_DISTANCE <= Camera::MAX_DISTANCE
);

impl Camera {
    /// How close to and far from its target the camera may be.
    pub const MIN_DISTANCE: f32 = 2.0;
    pub const MAX_DISTANCE: f32 = 5000.0;
    /// Framing a selection keeps the camera within this tighter range.
    pub const MIN_FRAME_DISTANCE: f32 = 5.0;
    pub const MAX_FRAME_DISTANCE: f32 = 3000.0;
    /// Framing leaves this much room around the selection (1 = touching the edges).
    pub const FRAME_MARGIN: f32 = 1.1;
    /// Radians: a little below the horizon up to almost straight down.
    pub const MIN_PITCH: f32 = -0.3;
    pub const MAX_PITCH: f32 = 1.5;
    /// The eye never goes lower than this above the ground.
    pub const MIN_EYE_HEIGHT: f32 = 0.3;
    /// Vertical field of view limits, in degrees.
    /// Low enough for the long lenses in Bryce's scenes (Techno City's is about 14°).
    pub const MIN_FOV: f32 = 5.0;
    pub const MAX_FOV: f32 = 100.0;

    pub fn position(&self) -> Vec3 {
        let (sy, cy) = self.yaw.sin_cos();
        let (sp, cp) = self.pitch.sin_cos();
        let p = self.target + Vec3::new(sy * cp, sp, cy * cp) * self.distance;
        Vec3::new(p.x, p.y.max(Self::MIN_EYE_HEIGHT), p.z)
    }

    /// Circles the target: `yaw` and `pitch` in radians, pitch kept within its limits.
    pub fn orbit(&mut self, yaw: f32, pitch: f32) {
        self.yaw += yaw;
        self.pitch = (self.pitch + pitch).clamp(Self::MIN_PITCH, Self::MAX_PITCH);
    }

    /// Slides the target over the ground: `right` across the view and `forward` away from the
    /// camera, level whatever its tilt, in world units.
    pub fn pan(&mut self, right: f32, forward: f32) {
        // Level right, whatever the roll: so this is the way the camera faces, flattened.
        let (sy, cy) = self.yaw.sin_cos();
        let r = Vec3::new(cy, 0.0, -sy);
        self.target += r * right + Vec3::Y.cross(r) * forward;
    }

    /// Raises (or lowers) the view. The target stays at or above the ground.
    pub fn lift(&mut self, up: f32) {
        self.target.y = (self.target.y + up).max(0.0);
    }

    /// Moves in or out: the distance is multiplied by `factor` (below 1 is closer), within
    /// limits.
    pub fn zoom(&mut self, factor: f32) {
        if factor.is_finite() && factor > 0.0 {
            self.distance = (self.distance * factor).clamp(Self::MIN_DISTANCE, Self::MAX_DISTANCE);
        }
    }

    /// Orthonormal (forward, right, up) basis.
    pub fn basis(&self) -> (Vec3, Vec3, Vec3) {
        let fwd = (self.target - self.position()).normalize_or(Vec3::NEG_Z);
        let right = fwd.cross(Vec3::Y).normalize_or(Vec3::X);
        let up = right.cross(fwd);
        let (s, c) = self.roll.sin_cos();
        (fwd, right * c - up * s, up * c + right * s)
    }

    /// World-space ray (origin, unit direction) through a point of the image, given in
    /// normalised device coordinates (x and y in -1..1, y up) for an image of `aspect` = w / h.
    pub fn ray(&self, x: f32, y: f32, aspect: f32) -> (Vec3, Vec3) {
        let tan = (self.fov_deg.to_radians() * 0.5).tan();
        let (f, r, u) = self.basis();
        (
            self.position(),
            (f + r * (x + self.shift.x) * tan * aspect + u * (y + self.shift.y) * tan).normalize(),
        )
    }

    /// Aims at the centre of the box `lo..hi` from far enough away to see all of it.
    pub fn frame_bounds(&mut self, lo: Vec3, hi: Vec3) {
        // Centred and level: a shifted or tilted window could miss what's being framed.
        self.shift = Vec2::ZERO;
        self.roll = 0.0;
        self.target = (lo + hi) * 0.5;
        let r = ((hi - lo).length() * 0.5).max(1.0);
        let fit = r / (self.fov_deg.to_radians() * 0.5).sin() * Self::FRAME_MARGIN;
        self.distance = fit.clamp(Self::MIN_FRAME_DISTANCE, Self::MAX_FRAME_DISTANCE);
    }

    /// Turns the camera, level, to look along `dir` (e.g. towards the sun).
    pub fn face(&mut self, dir: Vec3) {
        if dir.x.abs() + dir.z.abs() > 1e-4 {
            // `position` puts the eye at +(sin yaw, ·, cos yaw) from the target.
            self.yaw = (-dir.x).atan2(-dir.z);
        }
        self.pitch = 0.0;
        self.roll = 0.0;
    }

    /// Where new objects go: under the view's centre, on the ground.
    pub fn drop_point(&self) -> Vec3 {
        Vec3::new(self.target.x, 0.0, self.target.z)
    }

    pub fn to_doc(&self) -> CameraDoc {
        CameraDoc {
            yaw: self.yaw,
            pitch: self.pitch,
            distance: self.distance,
            target: self.target.to_array(),
            fov_deg: self.fov_deg,
            shift: self.shift.to_array(),
            roll: self.roll,
        }
    }

    /// A camera read from a project, its values kept within what the viewer allows.
    pub fn from_doc(c: &CameraDoc) -> Self {
        let finite = |v: f32, or: f32| if v.is_finite() { v } else { or };
        let d = Self::default();
        Self {
            yaw: finite(c.yaw, d.yaw),
            pitch: finite(c.pitch, d.pitch),
            distance: finite(c.distance, d.distance).clamp(Self::MIN_DISTANCE, Self::MAX_DISTANCE),
            target: Vec3::from_array(c.target.map(|v| finite(v, 0.0))),
            fov_deg: finite(c.fov_deg, d.fov_deg).clamp(Self::MIN_FOV, Self::MAX_FOV),
            shift: Vec2::from_array(c.shift.map(|v| finite(v, 0.0))),
            roll: finite(c.roll, 0.0),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn centre_ray_looks_at_the_target() {
        let c = Camera::default();
        let (o, d) = c.ray(0.0, 0.0, 1.5);
        assert!((o - c.position()).length() < 1e-5);
        assert!(d.dot((c.target - o).normalize()) > 0.9999);
        // Right of centre turns right, above centre turns up.
        let (_, right, up) = c.basis();
        assert!(c.ray(1.0, 0.0, 1.5).1.dot(right) > 0.1);
        assert!(c.ray(0.0, 1.0, 1.5).1.dot(up) > 0.1);
    }

    #[test]
    fn a_shifted_lens_moves_the_window_not_the_view_direction() {
        let c = Camera {
            shift: Vec2::new(0.5, -0.25),
            ..Camera::default()
        };
        let plain = Camera::default();
        assert_eq!(c.position(), plain.position());
        assert_eq!(c.basis(), plain.basis());
        // A point of the shifted picture sees what the plain one sees that far over.
        assert!((c.ray(0.0, 0.0, 1.5).1 - plain.ray(0.5, -0.25, 1.5).1).length() < 1e-6);
        // Framing recentres; projects keep the shift.
        assert_eq!(Camera::from_doc(&c.to_doc()).shift, c.shift);
        let mut framed = c;
        framed.frame_bounds(Vec3::ZERO, Vec3::ONE);
        assert_eq!(framed.shift, Vec2::ZERO);
    }

    #[test]
    fn a_rolled_camera_leans_around_its_view() {
        let level = Camera::default();
        let c = Camera { roll: 0.1, ..level };
        let ((f, r, u), (lf, lr, lu)) = (c.basis(), level.basis());
        assert_eq!(f, lf);
        // Its up leans to the right, its right dips, and the three stay square.
        assert!(u.dot(lr) > 0.09 && r.dot(lu) < -0.09, "{u} {r}");
        assert!(r.dot(u).abs() < 1e-6 && (r.length() - 1.0).abs() < 1e-6);
        // So what was level on the right of the picture now shows higher up.
        assert!(c.ray(0.5, 0.0, 1.0).1.y < level.ray(0.5, 0.0, 1.0).1.y);
        // Sliding over the ground stays level.
        let mut moved = c;
        moved.pan(10.0, 0.0);
        assert_eq!(moved.target.y, c.target.y);
        // Projects keep it, older ones have none, and framing levels the camera.
        assert_eq!(Camera::from_doc(&c.to_doc()).roll, 0.1);
        assert_eq!(Camera::from_doc(&level.to_doc()).roll, 0.0);
        let mut framed = c;
        framed.frame_bounds(Vec3::ZERO, Vec3::ONE);
        assert_eq!(framed.roll, 0.0);
    }

    #[test]
    fn stays_above_ground() {
        let c = Camera {
            pitch: -1.0,
            target: Vec3::ZERO,
            ..Camera::default()
        };
        assert!(c.position().y >= Camera::MIN_EYE_HEIGHT);
    }

    #[test]
    fn framing_sees_the_whole_box() {
        let mut c = Camera::default();
        c.frame_bounds(Vec3::new(10.0, 0.0, 10.0), Vec3::new(30.0, 20.0, 30.0));
        assert_eq!(c.target, Vec3::new(20.0, 10.0, 20.0));
        let r = Vec3::splat(10.0).length();
        let half = (c.fov_deg.to_radians() * 0.5).sin();
        assert!(c.distance * half >= r, "too close: {}", c.distance);
    }

    #[test]
    fn faces_a_direction_level() {
        let mut c = Camera::default();
        let towards = Vec3::new(1.0, 0.7, -1.0);
        c.face(towards);
        assert_eq!(c.pitch, 0.0);
        let (fwd, _, _) = c.basis();
        let flat = Vec3::new(towards.x, 0.0, towards.z).normalize();
        assert!(fwd.dot(flat) > 0.999, "{fwd}");
        // Straight up has no heading: only the pitch changes.
        let yaw = c.yaw;
        c.face(Vec3::Y);
        assert_eq!(c.yaw, yaw);
    }

    #[test]
    fn project_round_trip_and_bad_values() {
        let c = Camera {
            yaw: 1.0,
            pitch: 0.4,
            distance: 80.0,
            target: Vec3::new(1.0, 2.0, 3.0),
            fov_deg: 40.0,
            shift: Vec2::new(0.25, -0.5),
            roll: -0.02,
        };
        assert_eq!(Camera::from_doc(&c.to_doc()), c);
        let bad = CameraDoc {
            yaw: f32::NAN,
            pitch: f32::INFINITY,
            distance: 1e9,
            target: [f32::NAN, 1.0, 2.0],
            fov_deg: 1.0,
            shift: [f32::NAN, 0.5],
            roll: f32::NAN,
        };
        let c = Camera::from_doc(&bad);
        assert_eq!(c.yaw, Camera::default().yaw);
        assert_eq!(c.pitch, Camera::default().pitch);
        assert_eq!(c.distance, Camera::MAX_DISTANCE);
        assert_eq!(c.target, Vec3::new(0.0, 1.0, 2.0));
        assert_eq!(c.fov_deg, Camera::MIN_FOV);
        assert_eq!(c.shift, Vec2::new(0.0, 0.5));
        assert_eq!(c.roll, 0.0);
    }

    #[test]
    fn orbit_keeps_pitch_within_limits() {
        let mut c = Camera::default();
        let yaw = c.yaw;
        c.orbit(0.5, 10.0);
        assert_eq!(c.yaw, yaw + 0.5);
        assert_eq!(c.pitch, Camera::MAX_PITCH);
        c.orbit(0.0, -10.0);
        assert_eq!(c.pitch, Camera::MIN_PITCH);
    }

    #[test]
    fn pan_stays_level_and_lift_stays_above_ground() {
        // Looking well down: panning is still level.
        let mut c = Camera {
            pitch: Camera::MAX_PITCH,
            ..Default::default()
        };
        let (fwd, right, _) = c.basis();
        let before = c.target;
        c.pan(10.0, 0.0);
        assert!(((c.target - before) - right * 10.0).length() < 1e-4);
        let before = c.target;
        c.pan(0.0, 10.0);
        let moved = c.target - before;
        assert_eq!(moved.y, 0.0);
        assert!((moved.length() - 10.0).abs() < 1e-3 && moved.dot(fwd) > 0.0);
        c.lift(5.0);
        assert_eq!(c.target.y, before.y + 5.0);
        c.lift(-1000.0);
        assert_eq!(c.target.y, 0.0);
    }

    #[test]
    fn zoom_stays_within_limits() {
        let mut c = Camera::default();
        c.zoom(0.5);
        assert_eq!(c.distance, Camera::default().distance * 0.5);
        c.zoom(1e-9);
        assert_eq!(c.distance, Camera::MIN_DISTANCE);
        c.zoom(1e12);
        assert_eq!(c.distance, Camera::MAX_DISTANCE);
        // Nonsense factors are ignored rather than breaking the camera.
        for bad in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            c.zoom(bad);
            assert_eq!(c.distance, Camera::MAX_DISTANCE);
        }
    }

    #[test]
    fn framing_respects_its_own_range() {
        let mut c = Camera::default();
        c.frame_bounds(Vec3::ZERO, Vec3::splat(0.01));
        assert_eq!(c.distance, Camera::MIN_FRAME_DISTANCE);
        c.frame_bounds(Vec3::ZERO, Vec3::splat(1e6));
        assert_eq!(c.distance, Camera::MAX_FRAME_DISTANCE);
    }
}
