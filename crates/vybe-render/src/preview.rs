//! The scene Bryce's Materials Lab renders its preview in: a sphere just clear of a grey ground
//! under a Soft Sky with a little haze, lit by a sun from the right. Read out of the running
//! program, not measured from pictures (`docs/formats/preview.md`, "The Materials Lab's scene").
//! Coordinates here are Bryce's with z flipped and 1 unit = [`BRYCE_UNIT`].

use std::sync::Arc;

use glam::{Quat, Vec3};
use vybe_core::camera::Camera;
use vybe_core::material::ObjectMaterial;
use vybe_core::mesh::Primitive;
use vybe_core::scene::{BRYCE_UNIT, Object, Scene, SceneSky, Source, default_sun};
use vybe_formats::Rgb;
use vybe_formats::material::{ColorChannel, Material};
use vybe_formats::sky::Sky;
use vybe_materials::Tables;

use crate::scene::{RenderScene, TextureLookup};

/// Pixels along each side of Bryce's material previews.
pub const SIZE: u32 = 96;

/// The sphere, in Bryce units.
const RADIUS: f32 = 1.25;
const CENTRE_HEIGHT: f32 = 1.26;
/// The camera looks level, diagonally at the sphere, from this far along both x and z.
const EYE_OFFSET: f32 = 3.25;
const EYE_HEIGHT: f32 = 1.25;
/// The camera's turn about the vertical: it looks diagonally across Bryce's axes.
const YAW: f32 = std::f32::consts::FRAC_PI_4;
/// Across the square picture.
const FOV_DEG: f32 = 48.0;
const GROUND: f32 = 0.498;

/// The lab's sky: Soft Sky, haze and fog drawn, no clouds.
const SKY_FLAGS: u32 = 0x3e00_0083;

fn lab_sky() -> SceneSky {
    let white = Rgb([1.0; 3]);
    let blue = Rgb([0.2, 0.2, 1.0]);
    let sky = Sky {
        flags: SKY_FLAGS,
        cloud_height: 36.133,
        cumulus_color: Rgb([0.8; 3]),
        cirrus_color: white,
        base_color: blue,
        horizon_color: white,
        default_color: blue,
        shadow_intensity: 0.9,
        ambient_color: white,
        ambient_intensity: 1.0,
        haze_color: white,
        haze_amount: 0.4,
        fog_color: white,
        base_illumination_scale: 1.0,
        max_illumination_scale: 4.0,
        ..Sky::default()
    };
    let mut sun = default_sun();
    // 45° up, from the viewer's right. [`SunLight::direction`] has Bryce's z.
    let d = std::f64::consts::FRAC_1_SQRT_2;
    sun.direction = [d, d, 0.0];
    SceneSky::new(None, sky, Some(sun))
}

/// The world direction of `v`, given as the preview's viewer sees it: x right, y up, z towards
/// the viewer.
pub fn from_view(v: Vec3) -> Vec3 {
    Quat::from_rotation_y(YAW) * v
}

/// The scene with `material` on the sphere, and the camera to see it through.
pub fn build(
    material: &ObjectMaterial,
    texture: TextureLookup,
    tables: Arc<Tables>,
) -> (RenderScene, Camera) {
    let mut scene = Scene::default();
    scene.sky = Some(lab_sky());
    let mut ball = Object::new("sphere", Primitive::Sphere.mesh(), RADIUS * BRYCE_UNIT);
    // Parametric textures follow the shape's surface, so it has to know it's a sphere.
    ball.source = Source::Primitive(Primitive::Sphere);
    ball.position.y = CENTRE_HEIGHT * BRYCE_UNIT;
    ball.material = material.clone();
    scene.add(ball);
    let camera = Camera {
        yaw: YAW,
        pitch: 0.0,
        distance: EYE_OFFSET * std::f32::consts::SQRT_2 * BRYCE_UNIT,
        target: Vec3::new(0.0, EYE_HEIGHT * BRYCE_UNIT, 0.0),
        fov_deg: FOV_DEG,
        shift: Default::default(),
        roll: 0.0,
    };
    let ground = Material {
        diffuse_color: ColorChannel {
            color: Rgb([GROUND; 3]),
            ..Default::default()
        },
        ..Default::default()
    };
    let rs = RenderScene::new(&scene, texture, tables).with_ground(Some(ground));
    (rs, camera)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Settings, render};

    #[test]
    fn the_ball_is_known_to_be_a_sphere() {
        let m = ObjectMaterial::with_color([1.0; 3]);
        let (scene, _) = build(&m, &|_, _| None, Arc::new(Tables::fallback()));
        assert_eq!(scene.objects[0].shape, Some(Primitive::Sphere));
    }

    #[test]
    fn view_directions_follow_the_camera() {
        let (_, camera) = build(
            &ObjectMaterial::with_color([1.0; 3]),
            &|_, _| None,
            Arc::new(Tables::fallback()),
        );
        let towards_viewer = (camera.position() - camera.target).normalize();
        assert!(from_view(Vec3::Z).distance(towards_viewer) < 1e-5);
        assert!(from_view(Vec3::Y).distance(Vec3::Y) < 1e-5);
        // Bryce's sun, 45 degrees up along its x, is up and to the viewer's right.
        let sun = lab_sky().sun_dir();
        assert!(sun.dot(from_view(Vec3::X)) > 0.4 && sun.y > 0.7);
    }

    #[test]
    fn the_sphere_fills_the_middle_and_rests_on_the_ground() {
        // Red in light and shade, so the outline stands out from sky, ground and shadow.
        let mut m = ObjectMaterial::with_color([1.0, 0.0, 0.0]);
        m.material.ambient_color.color = Rgb([1.0, 0.0, 0.0]);
        m.material.ambience.value = 1.0;
        let (scene, cam) = build(&m, &|_, _| None, Arc::new(Tables::fallback()));
        let s = Settings {
            samples: 1,
            ..Default::default()
        };
        let img = render(&scene, &cam, (SIZE, SIZE), &s);
        let red = |x: u32, y: u32| {
            let p = img.pixel(x, y);
            p[0] > 30 && p[1] < 30 && p[2] < 30
        };
        // In Bryce's Materials Lab the outline spans x 18..77 and y 17..77.
        assert!(red(48, 19) && !red(48, 15), "top");
        assert!(red(48, 75) && !red(48, 80), "bottom");
        assert!(red(20, 48) && !red(15, 48), "left");
        assert!(red(75, 48) && !red(80, 48), "right");
    }
}
