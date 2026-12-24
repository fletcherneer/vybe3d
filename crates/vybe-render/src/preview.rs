//! The scene Bryce renders its material previews in: a sphere resting on a grey ground under a
//! blue sky, lit by a sun from the upper left. Measured from the CD's preset thumbnails (the
//! sphere's outline, the horizon and the shading of untextured spheres), not decoded.

use std::sync::Arc;

use glam::Vec3;
use vybe_core::camera::Camera;
use vybe_core::material::ObjectMaterial;
use vybe_core::mesh::Primitive;
use vybe_core::scene::{DEFAULT_OBJECT_SCALE, Object, Scene};
use vybe_formats::Rgb;
use vybe_formats::material::{ColorChannel, Material};
use vybe_materials::Tables;

use crate::scene::{Lighting, RenderScene, TextureLookup};
use crate::sky::Background;

/// Pixels along each side of Bryce's material previews.
pub const SIZE: u32 = 96;

/// The preview scene's settings. [`Default`] is the measured scene.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PreviewScene {
    /// Vertical field of view, degrees.
    pub fov_deg: f32,
    /// The camera's distance from the sphere's centre, in sphere radii. It looks level.
    pub distance: f32,
    /// How far below the sphere's centre the camera is, in sphere radii: Bryce's sphere sits
    /// a little above the middle of the picture.
    pub eye_below: f32,
    /// Unit vector towards the sun, in camera terms: x right, y up, z towards the camera.
    pub sun: Vec3,
    pub sun_intensity: f32,
    /// The sky's ambient colour × intensity.
    pub ambient: Vec3,
    pub shadow_intensity: f32,
    pub ground: Vec3,
    pub zenith: Vec3,
    pub horizon: Vec3,
}

impl Default for PreviewScene {
    fn default() -> Self {
        let c = |r: u8, g: u8, b: u8| Vec3::new(r.into(), g.into(), b.into()) / 255.0;
        Self {
            fov_deg: 55.0,
            distance: 2.93,
            eye_below: 0.08,
            sun: Vec3::new(-0.633, 0.766, 0.112).normalize(),
            sun_intensity: 0.9,
            ambient: Vec3::splat(0.7),
            shadow_intensity: 0.6,
            ground: Vec3::ONE,
            zenith: c(57, 90, 239),
            horizon: c(247, 247, 255),
        }
    }
}

impl PreviewScene {
    /// The scene with `material` on the sphere, and the camera to see it through.
    pub fn build(
        &self,
        material: &ObjectMaterial,
        texture: TextureLookup,
        tables: Arc<Tables>,
    ) -> (RenderScene, Camera) {
        let mut scene = Scene::default();
        let mut ball = Object::new("sphere", Primitive::Sphere.mesh(), DEFAULT_OBJECT_SCALE);
        ball.material = material.clone();
        scene.add(ball);
        let r = DEFAULT_OBJECT_SCALE;
        let camera = Camera {
            yaw: 0.0,
            pitch: 0.0,
            distance: self.distance * r,
            target: Vec3::new(0.0, r * (1.0 - self.eye_below), 0.0),
            fov_deg: self.fov_deg,
            shift: Default::default(),
        };
        // With yaw 0 the camera sits on +z looking down −z, so camera axes are world axes.
        let sun = self.sun.normalize_or(Vec3::Y);
        let ground = Material {
            diffuse_color: ColorChannel {
                color: Rgb(self.ground.to_array()),
                ..Default::default()
            },
            ..Default::default()
        };
        let mut rs = RenderScene::new(&scene, texture, tables).with_ground(Some(ground));
        rs.lighting = Lighting {
            sun_dir: sun,
            sun_color: Vec3::ONE,
            sun_intensity: self.sun_intensity,
            ambient: self.ambient,
            shadow_intensity: self.shadow_intensity,
            sky_light: None,
        };
        rs.background = Background {
            sun_dir: sun,
            zenith: self.zenith,
            horizon: self.horizon,
            haze_amount: 0.0,
            ..Background::default()
        };
        (rs, camera)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Settings, render};

    #[test]
    fn the_sphere_fills_the_middle_and_rests_on_the_ground() {
        // Red in light and shade, so the outline stands out from sky, ground and shadow.
        let mut m = ObjectMaterial::with_color([1.0, 0.0, 0.0]);
        m.material.ambient_color.color = Rgb([1.0, 0.0, 0.0]);
        m.material.ambience.value = 1.0;
        let (scene, cam) =
            PreviewScene::default().build(&m, &|_, _| None, Arc::new(Tables::fallback()));
        let s = Settings {
            samples: 1,
            ..Default::default()
        };
        let img = render(&scene, &cam, (SIZE, SIZE), &s);
        let red = |x: u32, y: u32| {
            let p = img.pixel(x, y);
            p[0] > 30 && p[1] < 30 && p[2] < 30
        };
        // Measured on Bryce's previews: the outline spans x 15..82 and y 12..79.
        assert!(red(48, 14) && !red(48, 10), "top");
        assert!(red(48, 77) && !red(48, 82), "bottom");
        assert!(red(17, 46) && !red(12, 46), "left");
        assert!(red(80, 46) && !red(85, 46), "right");
    }
}
