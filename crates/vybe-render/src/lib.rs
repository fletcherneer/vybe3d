//! vybe3d's CPU ray tracer. It shades surfaces the way Bryce 3D does (`docs/formats/shading.md`):
//! the material's channels, its procedural textures evaluated at every hit, the sun with
//! shadows, ambient and sky light, then reflection and refracted transparency. The sky and haze
//! rays see are still the viewport's preview model ([`sky`]).
//!
//! Build a [`RenderScene`] from a vybe3d scene, then render it in square tiles with
//! [`render_tiles`] (every thread working on its own), or the whole image with [`render`].

pub mod adaptive;
pub mod bvh;
pub mod mapping;
pub mod moon;
pub mod preview;
pub mod scene;
pub mod shade;
pub mod sky;
pub mod surface;
pub mod volume;

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use glam::Vec3;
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

    /// Copies a tile's pixels (as [`render_tiles`] reports them) into place. What falls
    /// outside the image is left out.
    pub fn put_tile(&mut self, tile: Tile, rgb: &[u8]) {
        if tile.x >= self.width {
            return;
        }
        let kept = tile.width.min(self.width - tile.x) as usize * 3;
        for (j, row) in rgb.chunks_exact(tile.width.max(1) as usize * 3).enumerate() {
            let y = tile.y as usize + j;
            if y >= self.height as usize {
                return;
            }
            let at = (y * self.width as usize + tile.x as usize) * 3;
            self.rgb[at..at + kept].copy_from_slice(&row[..kept]);
        }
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
            let c = scene.primary(o, d, settings);
            // Clip each sample, as Bryce's colours are clipped, before averaging.
            sum += c.clamp(Vec3::ZERO, Vec3::ONE);
        }
    }
    to_u8(sum / (n * n) as f32)
}

/// A tile's side in pixels: small enough that no thread is left long with the last one,
/// big enough to watch each arrive.
pub const TILE_SIDE: u32 = 48;

/// A rectangle of the image.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tile {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// The tiles covering a `width` × `height` image, in the order they're rendered: from the
/// middle outwards.
pub fn tiles((width, height): (u32, u32)) -> Vec<Tile> {
    let side = TILE_SIDE;
    let mut out: Vec<Tile> = (0..height.div_ceil(side))
        .flat_map(|j| (0..width.div_ceil(side)).map(move |i| (i * side, j * side)))
        .map(|(x, y)| Tile {
            x,
            y,
            width: side.min(width - x),
            height: side.min(height - y),
        })
        .collect();
    out.sort_by_key(|t| {
        // Twice the distance between centres, to stay in whole numbers.
        let dx = i64::from(2 * t.x + t.width) - i64::from(width);
        let dy = i64::from(2 * t.y + t.height) - i64::from(height);
        dx * dx + dy * dy
    });
    out
}

/// News of a tile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Progress {
    /// A thread has begun it.
    Started(Tile),
    /// Its pixels, RGB, top row first.
    Done(Tile, Vec<u8>),
}

/// Renders a `size` image tile by tile, each thread of the current pool taking the next one
/// as it finishes, and tells `report` as they start and finish (from those threads). Stops
/// early once `report` returns false.
pub fn render_tiles(
    scene: &RenderScene,
    camera: &Camera,
    size: (u32, u32),
    settings: &Settings,
    report: impl Fn(Progress) -> bool + Sync,
) {
    let tiles = tiles(size);
    let (next, stop) = (AtomicUsize::new(0), AtomicBool::new(false));
    let tell = |news| {
        if !report(news) {
            stop.store(true, Ordering::Relaxed);
        }
    };
    rayon::broadcast(|_| {
        while !stop.load(Ordering::Relaxed)
            && let Some(&tile) = tiles.get(next.fetch_add(1, Ordering::Relaxed))
        {
            tell(Progress::Started(tile));
            if stop.load(Ordering::Relaxed) {
                return;
            }
            let rgb = (tile.y..tile.y + tile.height)
                .flat_map(|y| (tile.x..tile.x + tile.width).map(move |x| (x, y)))
                .flat_map(|at| render_pixel(scene, camera, size, at, settings))
                .collect();
            tell(Progress::Done(tile, rgb));
        }
    });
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
    let image = Mutex::new(Image::new(width, height));
    render_tiles(scene, camera, (width, height), settings, |news| {
        if let Progress::Done(tile, rgb) = news {
            image
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .put_tile(tile, &rgb);
        }
        true
    });
    image.into_inner().unwrap_or_else(|e| e.into_inner())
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
    fn tiles_cover_the_image_once_from_the_middle_out() {
        for size in [(200u32, 130u32), (48, 48), (1, 97)] {
            let mut seen = vec![0; (size.0 * size.1) as usize];
            for t in tiles(size) {
                for y in t.y..t.y + t.height {
                    for x in t.x..t.x + t.width {
                        seen[(y * size.0 + x) as usize] += 1;
                    }
                }
            }
            assert!(seen.iter().all(|&n| n == 1), "{size:?}");
        }
        let first = tiles((480, 480))[0];
        assert!((192..=240).contains(&first.x) && (192..=240).contains(&first.y));
        assert!(tiles((0, 10)).is_empty());
    }

    #[test]
    fn the_tiles_make_the_same_picture_as_one_pixel_at_a_time() {
        let (scene, cam) = sphere_scene(ObjectMaterial::with_color([0.2, 0.8, 0.2]));
        let size = (70, 53);
        let img = render(&scene, &cam, size, &quick());
        for y in 0..size.1 {
            for x in 0..size.0 {
                let want = render_pixel(&scene, &cam, size, (x, y), &quick());
                assert_eq!(img.pixel(x, y), want, "{x},{y}");
            }
        }
    }

    #[test]
    fn every_tile_is_reported_started_then_done_and_it_can_be_stopped() {
        let (scene, cam) = sphere_scene(ObjectMaterial::default());
        let size = (200, 150);
        let log = Mutex::new(Vec::new());
        with_threads(3, || {
            render_tiles(&scene, &cam, size, &quick(), |news| {
                log.lock().unwrap().push(news);
                true
            });
        });
        let log = log.into_inner().unwrap();
        for tile in tiles(size) {
            let started = log.iter().position(|p| *p == Progress::Started(tile));
            let done = log
                .iter()
                .position(|p| matches!(p, Progress::Done(t, _) if *t == tile));
            assert!(started.unwrap() < done.unwrap(), "{tile:?}");
        }
        assert_eq!(log.len(), 2 * tiles(size).len());
        // Told to stop, each thread gives up at once.
        let calls = AtomicUsize::new(0);
        with_threads(3, || {
            render_tiles(&scene, &cam, size, &quick(), |_| {
                calls.fetch_add(1, Ordering::Relaxed);
                false
            });
        });
        assert!(calls.into_inner() <= 3);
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
            scene.trace(
                from,
                -Vec3::Y,
                settings,
                0,
                Vec3::ONE,
                crate::shade::Medium::AIR,
            )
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
        let seen = scene.trace(
            from,
            -Vec3::Y,
            &quick(),
            0,
            Vec3::ONE,
            crate::shade::Medium::AIR,
        );
        let sky = scene.background.color(Vec3::ZERO, Vec3::Y);
        assert!((seen - sky).length() < 0.05, "{seen} vs {sky}");
        let off = Settings {
            reflections: false,
            ..quick()
        };
        // Black, but for a little haze.
        assert!(
            scene
                .trace(
                    from,
                    -Vec3::Y,
                    &off,
                    0,
                    Vec3::ONE,
                    crate::shade::Medium::AIR
                )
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
        let through = scene.trace(from, dir, &quick(), 0, Vec3::ONE, crate::shade::Medium::AIR);
        let empty = RenderScene::new(
            &Scene::default(),
            &no_textures,
            Arc::new(Tables::fallback()),
        );
        let behind = empty.trace(from, dir, &quick(), 0, Vec3::ONE, crate::shade::Medium::AIR);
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
            crate::shade::Medium::AIR,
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
        // A tile hanging off the image is trimmed.
        let mut img = Image::new(4, 4);
        let tile = Tile {
            x: 3,
            y: 3,
            width: 2,
            height: 2,
        };
        img.put_tile(tile, &[9; 12]);
        assert_eq!((img.pixel(3, 3), img.pixel(2, 3)), ([9; 3], [0; 3]));
    }
}
