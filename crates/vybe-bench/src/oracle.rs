//! Reference pictures of the texture presets, drawn by the original's own evaluator
//! (`re/texture-oracle`): the thumbnails saved in the CD's presets are often out of date.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

use anyhow::{Context, Result, bail, ensure};
use vybe_ccmf::CcmfFile;
use vybe_formats::texture::{Texture, read_library};
use vybe_materials::texture::preview_point;
use vybe_render::Image;

use crate::library::Library;
use crate::{Paths, cases, picture};

/// The width and height of Bryce's flat texture preview.
const SIDE: usize = 96;
/// The evaluator's block in words, and where its parts are.
const BLOCK: usize = 320;
/// Byte offset of the texture's words in the resource (docs/formats/texture.md).
const WORDS: usize = 0x1f4;
const STORED: usize = 0x109;
/// The block has no room in the file for this word: one past the output colour.
const PADDING: usize = 0xe1;
const COMPONENT: usize = 0x14;
const COMPONENT_WORDS: usize = 0x44;
/// A component's angles, scales and phase amplitude: integers in the file, floats in memory.
const AS_FLOAT: [usize; 11] = [3, 4, 5, 6, 7, 9, 10, 11, 12, 13, 14];
/// The same for the texture-wide warp's amplitude, angles and scales.
const WARP_AS_FLOAT: std::ops::RangeInclusive<usize> = 5..=10;
const WARP_MATRIX: usize = 0xea;
/// Where a component's two derived matrices sit.
const MATRICES: [usize; 2] = [24, 46];

/// A stored texture as the evaluator wants it in memory, apart from the function pointers the
/// oracle fills in. `data` is the whole resource, of either byte order.
fn block(data: &[u8], texture: &Texture) -> Result<Vec<u32>> {
    let big_endian = data.get(..4) != Some(&[1, 0, 0, 0]);
    let word = |i: usize| -> Result<u32> {
        let at = WORDS + 4 * i;
        let b = data.get(at..at + 4).context("the texture is cut short")?;
        let b = [b[0], b[1], b[2], b[3]];
        Ok(if big_endian {
            u32::from_be_bytes(b)
        } else {
            u32::from_le_bytes(b)
        })
    };
    let mut block = vec![0u32; BLOCK];
    for (i, out) in block.iter_mut().enumerate().take(STORED) {
        *out = word(if i < PADDING { i + 1 } else { i })?;
    }
    // Doubles are swapped as a whole in big-endian files, so take them from the decoder.
    for (k, component) in texture.components.iter().enumerate().take(3) {
        let base = COMPONENT + COMPONENT_WORDS * k;
        let matrices = [component.stored_matrix, component.stored_phase_matrix];
        for (at, matrix) in MATRICES.into_iter().zip(matrices) {
            for (j, v) in matrix.iter().enumerate() {
                let bits = v.to_bits();
                block[base + at + 2 * j] = bits as u32;
                block[base + at + 2 * j + 1] = (bits >> 32) as u32;
            }
        }
    }
    // Bryce rebuilds the warp's matrix on load; not every preset has a usable one saved.
    for (j, v) in texture.warp.matrix().iter().enumerate() {
        let bits = v.to_bits();
        block[WARP_MATRIX + 2 * j] = bits as u32;
        block[WARP_MATRIX + 2 * j + 1] = (bits >> 32) as u32;
    }
    let component = |k: usize| AS_FLOAT.map(|i| COMPONENT + COMPONENT_WORDS * k + i);
    for i in (0..3).flat_map(component).chain(WARP_AS_FLOAT) {
        block[i] = (block[i].cast_signed() as f32).to_bits();
    }
    Ok(block)
}

/// One preset to draw.
struct Job {
    library: String,
    index: usize,
    block: Vec<u32>,
    /// Without a colour output the preview is flat grey, whatever the evaluator leaves.
    coloured: bool,
}

fn jobs(presets: &Path) -> Result<Vec<Job>> {
    let mut out = Vec::new();
    for path in cases::files(presets) {
        if !path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("brt"))
        {
            continue;
        }
        let library = path
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let file = CcmfFile::parse(std::fs::read(&path)?)
            .with_context(|| format!("in {}", path.display()))?;
        let resources = file.resources()?;
        for (index, preset) in read_library(&file)?.into_iter().enumerate() {
            let resource = resources
                .iter()
                .find(|r| r.type_name == "C3dTexture" && r.id == preset.id)
                .context("a preset without its texture")?;
            let data = file.resource_data(resource)?;
            out.push(Job {
                library: library.clone(),
                index,
                block: block(&data, &preset.texture)
                    .with_context(|| format!("in {library}, {}", preset.name))?,
                coloured: preset.texture.outputs & vybe_formats::texture::OUT_COLOR != 0,
            });
        }
    }
    Ok(out)
}

/// What the oracle reads for one texture: the block, then every pixel of the preview.
fn request(job: &Job, out: &mut Vec<u8>) {
    for w in &job.block {
        out.extend_from_slice(&w.to_le_bytes());
    }
    out.extend_from_slice(&((SIDE * SIDE) as u32).to_le_bytes());
    for i in 0..SIDE * SIDE {
        let (p, env) = preview_point(i % SIDE, i / SIDE, SIDE);
        for v in [p[0], p[1], p[2], env.altitude, env.slope, env.orientation] {
            out.extend_from_slice(&v.to_le_bytes());
        }
    }
}

/// The oracle's answer for one texture as a picture.
fn picture_of(colours: &[u8], coloured: bool) -> Image {
    let mut out = Image::new(SIDE as u32, SIDE as u32);
    let pixels = out.rgb.as_chunks_mut::<3>().0;
    for (px, c) in pixels.iter_mut().zip(colours.as_chunks::<4>().0) {
        *px = if coloured {
            [c[2], c[1], c[0]]
        } else {
            [0x7f; 3]
        };
    }
    out
}

fn build(paths: &Paths) -> Result<std::path::PathBuf> {
    let work = paths.bench.join("work");
    std::fs::create_dir_all(&work)?;
    let out = work.join("texture-oracle");
    let status = Command::new("gcc")
        .args([
            "-m32",
            "-nostdlib",
            "-static",
            "-ffreestanding",
            "-fno-pie",
            "-no-pie",
            "-fno-stack-protector",
            "-mfpmath=387",
            "-O1",
            "-Wl,-Ttext-segment=0x20000000",
            "-o",
        ])
        .arg(&out)
        .arg(paths.root.join("re/texture-oracle/oracle.c"))
        .status()
        .context("running gcc")?;
    ensure!(status.success(), "gcc couldn't build the texture oracle");
    Ok(out)
}

/// Draws every texture preset with the original's evaluator into the reference library.
pub fn capture(paths: &Paths, lib: &Library) -> Result<()> {
    let exe = paths.data.join("prog/Bryce 3D.exe");
    let program = std::fs::read(&exe).with_context(|| format!("reading {}", exe.display()))?;
    let jobs = jobs(&paths.data.join("prog/Presets"))?;
    ensure!(!jobs.is_empty(), "no texture presets to draw");
    let mut child = Command::new(build(paths)?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .context("starting the texture oracle")?;
    let mut input = child.stdin.take().context("no pipe to the oracle")?;
    let mut request_bytes = (program.len() as u32).to_le_bytes().to_vec();
    request_bytes.extend_from_slice(&program);
    for job in &jobs {
        request(job, &mut request_bytes);
    }
    // Written from another thread, as the oracle answers while it's still being asked.
    let writer = std::thread::spawn(move || input.write_all(&request_bytes));
    let output = child.wait_with_output()?;
    let size = 4 * SIDE * SIDE;
    if !output.status.success() || output.stdout.len() != size * jobs.len() {
        let done = output.stdout.len() / size;
        let at = jobs
            .get(done)
            .map(|j| format!("{} {:02}", j.library, j.index));
        bail!(
            "the texture oracle stopped ({}) at {}",
            output.status,
            at.unwrap_or_default()
        );
    }
    writer
        .join()
        .ok()
        .context("writing to the oracle failed")??;
    for (job, colours) in jobs.iter().zip(output.stdout.chunks_exact(size)) {
        let path = lib.texture_path(&job.library, job.index);
        picture::write_png(&path, &picture_of(colours, job.coloured))?;
    }
    println!("drew {} texture references", jobs.len());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_block_is_read_in_either_byte_order_and_skips_the_padding_word() {
        let texture = Texture::default();
        for big in [false, true] {
            let bytes = |v: u32| {
                if big {
                    v.to_be_bytes()
                } else {
                    v.to_le_bytes()
                }
            };
            let mut data = vec![0u8; WORDS + 4 * STORED + 4];
            data[..4].copy_from_slice(&bytes(1));
            for i in 0..=STORED {
                data[WORDS + 4 * i..][..4].copy_from_slice(&bytes(i as u32));
            }
            let b = block(&data, &texture).unwrap();
            assert_eq!(b.len(), BLOCK);
            assert_eq!(b[0], 1);
            assert_eq!(b[PADDING - 1], PADDING as u32);
            assert_eq!(b[PADDING], PADDING as u32, "no word is skipped after it");
            assert_eq!(b[COMPONENT + 3], (COMPONENT as f32 + 4.0).to_bits());
        }
        assert!(block(&[1, 0, 0, 0], &texture).is_err(), "cut short");

        // The warp's numbers become floats too, and it gets the matrix Bryce would build.
        let mut texture = Texture::default();
        texture.warp.angles = [30, 45];
        texture.warp.scales = [51; 3];
        let mut data = vec![0u8; WORDS + 4 * STORED + 4];
        data[..4].copy_from_slice(&1u32.to_le_bytes());
        data[WORDS + 4 * 6..][..4].copy_from_slice(&200u32.to_le_bytes());
        let b = block(&data, &texture).unwrap();
        assert_eq!(b[*WARP_AS_FLOAT.start()], 200f32.to_bits());
        let bits = texture.warp.matrix()[0].to_bits();
        assert_eq!(
            [b[WARP_MATRIX], b[WARP_MATRIX + 1]],
            [bits as u32, (bits >> 32) as u32]
        );
    }

    #[test]
    fn colours_become_pixels_and_uncoloured_textures_are_grey() {
        let colours = [0x03, 0x02, 0x01, 0x00].repeat(SIDE * SIDE);
        assert_eq!(picture_of(&colours, true).rgb[..3], [1, 2, 3]);
        assert_eq!(picture_of(&colours, false).rgb[..3], [0x7f; 3]);
    }
}
