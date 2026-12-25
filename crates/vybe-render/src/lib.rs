//! vybe3d's CPU ray tracer. It shades surfaces the way Bryce 3D does (`docs/formats/shading.md`):
//! the material's channels, its procedural textures evaluated at every hit, the sun with
//! shadows, ambient and sky light, then reflection and refracted transparency. The sky and haze
//! rays see are still the viewport's preview model ([`sky`]).
//!
//! Build a [`RenderScene`] from a vybe3d scene, then render bands of rows with
//! [`render_rows`] (in parallel) and put them together, or the whole image with [`render`].

pub mod bvh;
pub mod mapping;
pub mod preview;
pub mod scene;
pub mod shade;
pub mod sky;
pub mod surface;
pub mod volume;

use glam::Vec3;
use rayon::prelude::*;
use vybe_core::camera::Camera;

pub use scene::{RenderScene, TextureLookup};
pub use shade::Settings;

/// An 8-bit RGB image, rows top to bottom.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Image {
    pub width: u32,
    pub height: u32,
    pub rgb: Vec<u8>,
}

impl Image {
    pub fn new(width: u32, height: u32) -> Self {
        Self {
            width,
            height,
            rgb: vec![0; width as usize * height as usize * 3],
        }
    }

    pub fn pixel(&self, x: u32, y: u32) -> [u8; 3] {
        let i = (y as usize * self.width as usize + x as usize) * 3;
        [self.rgb[i], self.rgb[i + 1], self.rgb[i + 2]]
    }

    /// Copies `rows` (as [`render_rows`] returns them) in, starting at row `y`.
    pub fn put_rows(&mut self, y: u32, rows: &[u8]) {
        let start = (y as usize * self.width as usize * 3).min(self.rgb.len());
        let end = (start + rows.len()).min(self.rgb.len());
        self.rgb[start..end].copy_from_slice(&rows[..end - start]);
    }
}

/// Bryce's colours are 0..1 and go straight to 8 bits, clipped.
fn to_u8(c: Vec3) -> [u8; 3] {
    c.to_array()
        .map(|v| (v.clamp(0.0, 1.0) * 255.0 + 0.5) as u8)
}

/// One pixel of a `width` × `height` image seen through `camera`: the average of n × n rays
/// spread over it.
pub fn render_pixel(
    scene: &RenderScene,
    camera: &Camera,
    (width, height): (u32, u32),
    (x, y): (u32, u32),
    settings: &Settings,
) -> [u8; 3] {
    let n = settings.samples.max(1);
    let aspect = width as f32 / height.max(1) as f32;
    let mut sum = Vec3::ZERO;
    for j in 0..n {
        for i in 0..n {
            let px = x as f32 + (i as f32 + 0.5) / n as f32;
            let py = y as f32 + (j as f32 + 0.5) / n as f32;
            let ndc_x = px / width.max(1) as f32 * 2.0 - 1.0;
            let ndc_y = 1.0 - py / height.max(1) as f32 * 2.0;
            let (o, d) = camera.ray(ndc_x, ndc_y, aspect);
            let c = scene.trace(o, d, settings, 0, Vec3::ONE, 1.0);
            // Clip each sample, as Bryce's colours are clipped, before averaging.
            sum += c.clamp(Vec3::ZERO, Vec3::ONE);
        }
    }
    to_u8(sum / (n * n) as f32)
}

/// Rows `rows` of a `width` × `height` image, RGB, top row first. Rows run in parallel.
pub fn render_rows(
    scene: &RenderScene,
    camera: &Camera,
    (width, height): (u32, u32),
    rows: std::ops::Range<u32>,
    settings: &Settings,
) -> Vec<u8> {
    let rows = rows.start.min(height)..rows.end.min(height);
    rows.into_par_iter()
        .flat_map_iter(|y| {
            (0..width)
                .flat_map(move |x| render_pixel(scene, camera, (width, height), (x, y), settings))
        })
        .collect()
}

/// Runs `work` with rendering limited to `threads` processor threads (0: all of them).
pub fn with_threads<R: Send>(threads: usize, work: impl FnOnce() -> R + Send) -> R {
    let pool = (threads > 0)
        .then(|| {
            rayon::ThreadPoolBuilder::new()
                .num_threads(threads)
                .build()
                .ok()
        })
        .flatten();
    match pool {
        Some(pool) => pool.install(work),
        None => work(),
    }
}

/// The whole image at once.
pub fn render(
    scene: &RenderScene,
    camera: &Camera,
    (width, height): (u32, u32),
    settings: &Settings,
) -> Image {
    Image {
        width,
        height,
        rgb: render_rows(scene, camera, (width, height), 0..height, settings),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use vybe_core::material::ObjectMaterial;
    use vybe_core::mesh::Primitive;
    use vybe_core::scene::{Object, Scene};
    use vybe_formats::texture::Texture;
    use vybe_materials::Tables;

    fn no_textures(_: &ObjectMaterial, _: u32) -> Option<Texture> {
        None
    }

    fn sphere_scene(material: ObjectMaterial) -> (RenderScene, Camera) {
        let mut scene = Scene::default();
        let mut o = Object::new("ball", Primitive::Sphere.mesh(), 10.0);
        o.material = material;
        scene.add(o);
        let r = RenderScene::new(&scene, &no_textures, Arc::new(Tables::fallback()));
        // With the sun behind the camera.
        let mut cam = Camera::default();
        cam.frame_bounds(Vec3::new(-10.0, 0.0, -10.0), Vec3::new(10.0, 20.0, 10.0));
        cam.face(-r.lighting.sun_dir);
        cam.pitch = 0.2;
        (r, cam)
    }

    fn quick() -> Settings {
        Settings {
            samples: 1,
            ..Default::default()
        }
    }

    #[test]
    fn a_sphere_shows_its_colour_against_the_sky() {
        let (scene, cam) = sphere_scene(ObjectMaterial::with_color([1.0, 0.0, 0.0]));
        let img = render(&scene, &cam, (32, 32), &quick());
        assert_eq!(img.rgb.len(), 32 * 32 * 3);
        let mid = img.pixel(16, 16);
        assert!(mid[0] > 2 * mid[1].max(1) && mid[0] > 40, "{mid:?}");
        // The top corner is sky: bluish.
        let sky = img.pixel(0, 0);
        assert!(sky[2] > sky[0], "{sky:?}");
    }

    #[test]
    fn rows_fit_together() {
        let (scene, cam) = sphere_scene(ObjectMaterial::with_color([0.2, 0.8, 0.2]));
        let whole = render(&scene, &cam, (16, 12), &quick());
        let mut pieced = Image::new(16, 12);
        for y in (0..12).step_by(5) {
            let rows = render_rows(&scene, &cam, (16, 12), y..y + 5, &quick());
            pieced.put_rows(y, &rows);
        }
        assert_eq!(pieced, whole);
    }

    #[test]
    fn shadows_darken_the_ground() {
        let (scene, cam) = sphere_scene(ObjectMaterial::with_color([0.5; 3]));
        let sun = scene.lighting.sun_dir;
        // A point on the ground straight down-sun of the sphere's centre is in its shadow.
        let centre = Vec3::new(0.0, 10.0, 0.0);
        let shadowed = centre - sun * (10.0 / sun.y);
        let open = Vec3::new(60.0, 0.0, 60.0);
        let look = |p: Vec3, settings: &Settings| {
            let from = p + Vec3::new(0.0, 5.0, 0.0);
            scene.trace(from, -Vec3::Y, settings, 0, Vec3::ONE, 1.0)
        };
        let s = quick();
        assert!(look(shadowed, &s).length() < look(open, &s).length() * 0.8);
        let off = Settings {
            shadows: false,
            ..s
        };
        assert!((look(shadowed, &off) - look(open, &off)).length() < 1e-3);
        let _ = cam;
    }

    #[test]
    fn mirrors_reflect_and_glass_lets_light_through() {
        let mut mirror = ObjectMaterial::with_color([0.0; 3]);
        mirror.material.diffusion.value = 0.0;
        mirror.material.ambience.value = 0.0;
        mirror.material.reflection.value = 1.0;
        let (scene, _) = sphere_scene(mirror.clone());
        // Straight down onto the top of the sphere: the mirror shows the sky above.
        let from = Vec3::new(0.0, 40.0, 0.0);
        let seen = scene.trace(from, -Vec3::Y, &quick(), 0, Vec3::ONE, 1.0);
        let sky = scene.background.color(Vec3::ZERO, Vec3::Y);
        assert!((seen - sky).length() < 0.05, "{seen} vs {sky}");
        let off = Settings {
            reflections: false,
            ..quick()
        };
        // Black, but for a little haze.
        assert!(
            scene
                .trace(from, -Vec3::Y, &off, 0, Vec3::ONE, 1.0)
                .length()
                < 0.05
        );

        let mut glass = mirror;
        glass.material.reflection.value = 0.0;
        glass.material.transparency.value = 1.0;
        glass.material.refraction = 1.0;
        let (scene, _) = sphere_scene(glass);
        // Through the sphere, what's behind it, as if it weren't there.
        let (from, dir) = (
            Vec3::new(-40.0, 10.0, 0.0),
            Vec3::new(1.0, -0.1, 0.0).normalize(),
        );
        let through = scene.trace(from, dir, &quick(), 0, Vec3::ONE, 1.0);
        let empty = RenderScene::new(
            &Scene::default(),
            &no_textures,
            Arc::new(Tables::fallback()),
        );
        let behind = empty.trace(from, dir, &quick(), 0, Vec3::ONE, 1.0);
        assert!((through - behind).length() < 0.05, "{through} vs {behind}");
    }

    #[test]
    fn depth_limits_bounces() {
        let mut mirror = ObjectMaterial::with_color([0.0; 3]);
        mirror.material.diffusion.value = 0.0;
        mirror.material.ambience.value = 0.0;
        mirror.material.reflection.value = 1.0;
        let (scene, _) = sphere_scene(mirror);
        let flat = Settings {
            max_depth: 0,
            ..quick()
        };
        let c = scene.trace(
            Vec3::new(0.0, 40.0, 0.0),
            -Vec3::Y,
            &flat,
            0,
            Vec3::ONE,
            1.0,
        );
        assert!(c.length() < 0.05, "only haze: {c}");
    }

    #[test]
    fn rendering_keeps_to_the_threads_asked_for() {
        assert_eq!(with_threads(2, rayon::current_num_threads), 2);
        assert_eq!(
            with_threads(0, rayon::current_num_threads),
            rayon::current_num_threads()
        );
    }

    #[test]
    fn colours_clip_to_bytes() {
        assert_eq!(to_u8(Vec3::new(-1.0, 0.5, 2.0)), [0, 128, 255]);
        assert_eq!(to_u8(Vec3::new(f32::NAN, 0.0, 1.0))[1..], [0, 255]);
    }

    #[test]
    fn an_empty_image_is_fine() {
        let (scene, cam) = sphere_scene(ObjectMaterial::default());
        assert!(render(&scene, &cam, (0, 0), &quick()).rgb.is_empty());
        assert!(render_rows(&scene, &cam, (4, 4), 10..20, &quick()).is_empty());
    }
}
