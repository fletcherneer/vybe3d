//! `C3dTexture` (Deep Texture Editor procedural textures) and `.brt` texture preset libraries.
//! Layout and evidence: `docs/formats/texture.md`. Evaluation lives in `vybe-materials`.

use crate::Result;
use crate::preview::{self, Preview};
use crate::reader::Payload;
use vybe_ccmf::CcmfFile;

/// Payload length (every texture on the CD has exactly this size).
const LEN: usize = 0x634;
/// The base texture block (mapping).
const BASE: usize = 0x108;
/// The texture block: components, combination and finishing.
const BLOCK: usize = 0x1f4;
/// Words per component, and where components A, B and C start.
const COMPONENT_WORDS: usize = 0x44;
const COMPONENTS: [usize; 3] = [0x15, 0x59, 0x9d];

/// Output bits, used by the texture (word 2) and by each component (k0).
pub const OUT_ALPHA: u32 = 1;
pub const OUT_COLOR: u32 = 2;
pub const OUT_BUMP: u32 = 4;

/// A packed noise word: kernel, dimensions, octave mode and detail.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Noise {
    /// Kernel index (0 = none … 26 = Time Random), see the doc's kernel table.
    pub kernel: u8,
    /// 0 = 1D, 1 = 2D, 2 = 3D (3 doesn't occur and is treated as 3D).
    pub dims: u8,
    /// Octave mode (0 = Standard … 12 = Displaced Max).
    pub mode: u8,
    /// Number of extra octaves, 0–9.
    pub detail: u8,
}

impl Noise {
    /// Whether every field is one [`Noise::from_word`] could give: for values read from
    /// somewhere other than a texture's own words.
    pub fn is_valid(&self) -> bool {
        self.kernel < 64 && self.dims < 4 && self.detail < 10
    }

    pub fn from_word(w: u32) -> Self {
        let hi = w >> 8;
        Self {
            kernel: ((w >> 2) & 0x3f) as u8,
            dims: (w & 3) as u8,
            mode: (hi / 10).min(255) as u8,
            detail: (hi % 10) as u8,
        }
    }
}

/// A value filter: `kind` picks the formula, `n`, `a` and `b` are its parameters.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Filter {
    pub kind: u32,
    pub n: i32,
    pub a: f32,
    pub b: f32,
}

/// Maps a value to a colour: `mode` picks the gradient, `colors` are `0x00RRGGBB`.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ColorMap {
    pub mode: u32,
    /// The colour space the map's colours are combined in: 0 RGB, 64 HLS.
    pub word: u32,
    pub colors: [[u8; 3]; 3],
}

/// One of a texture's (up to three) components.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Component {
    /// `OUT_*` bits.
    pub outputs: u32,
    pub bump_setting: u32,
    pub noise: Noise,
    /// Angles a, b in degrees, then the three axis scales.
    pub angles: [f32; 2],
    pub scales: [f32; 3],
    pub phase: Noise,
    pub phase_amplitude: f32,
    pub phase_angles: [f32; 2],
    pub phase_scales: [f32; 3],
    pub filter: Filter,
    pub map: ColorMap,
    /// The matrices Bryce saved with the component (derived data, kept to check our maths).
    pub stored_matrix: [f64; 9],
    pub stored_phase_matrix: [f64; 9],
}

/// How one component merges into the result so far.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Combination {
    /// The combination mode (0 = Parallel … 18 = Difference).
    pub mode: u32,
    pub color: u32,
    pub bump: u32,
    pub alpha: u32,
}

/// Noise that moves the point before any component reads it (header words 5–11, matrix at
/// word 0xea; @0x5a6570). None when the amplitude or the kernel is 0.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct Warp {
    pub noise: Noise,
    /// ÷ 3600 is how far the noise moves the point.
    pub amplitude: i32,
    pub angles: [i32; 2],
    pub scales: [i32; 3],
    /// The noise matrix saved with the texture.
    pub stored_matrix: [f64; 9],
}

impl Warp {
    /// The matrix into the noise's space: like a component's, with the first angle turned 90°.
    pub fn matrix(&self) -> [f64; 9] {
        let built = rotation_matrix(
            f64::from(self.angles[0]) + 90.0,
            f64::from(self.angles[1]),
            self.scales.map(f64::from),
        );
        pick(&self.stored_matrix, built, 1.0)
    }
}

/// A coordinate of a mirrored texture (@0x55f300): runs 0 up to 1 and back, stopping just
/// short of 1.
pub fn mirror(x: f64) -> f64 {
    (1.0 - (x.rem_euclid(2.0) - 1.0).abs()).min(MIRROR_TOP)
}

/// The highest coordinate a mirrored texture is read at.
const MIRROR_TOP: f64 = 0.99;

/// A decoded procedural texture.
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Texture {
    pub name: String,
    /// Mapping mode from the base block (meaning not decoded yet).
    pub mapping: u32,
    /// Whether every other repeat is turned over, so tiles meet without a seam (base block
    /// flag, @0x55f440).
    #[cfg_attr(feature = "serde", serde(default))]
    pub mirrored: bool,
    /// Per-axis scale from the base block.
    pub scale: [f64; 3],
    /// What the base block adds to the point after scaling it.
    pub offset: [f64; 3],
    /// A quaternion (x, y, z, w) the point is turned by first; none when w is 0.
    pub rotation: [f64; 4],
    /// `OUT_*` bits: what the texture produces.
    pub outputs: u32,
    /// Turbulence applied to the whole texture.
    #[cfg_attr(feature = "serde", serde(default))]
    pub warp: Warp,
    /// One to three components.
    pub components: Vec<Component>,
    /// How B joins A, then how C joins the result.
    pub combine: [Combination; 2],
    pub final_filter: Filter,
    pub final_map: ColorMap,
    /// Finishing mode (word 0x106).
    pub finish: u32,
    /// Colour space conversion (word 0x107): 1 and 2 are HLS conversions.
    pub color_space: u32,
}

/// The base block's offset and rotation quaternion.
const OFFSET: usize = 0x12c;
const ROTATION: usize = 0x144;

impl Texture {
    /// Where a mapping-space point falls for this texture (@0x55f440): turned by the
    /// rotation, scaled (a scale of 0 counts as 1), then moved by the offset.
    pub fn place(&self, m: [f64; 3]) -> [f64; 3] {
        let r = self.turn();
        let turned: [f64; 3] = std::array::from_fn(|i| (0..3).map(|j| r[i][j] * m[j]).sum());
        std::array::from_fn(|i| {
            let s = self.scale[i];
            let s = if s.is_finite() && s != 0.0 { s } else { 1.0 };
            let o = self.offset[i];
            turned[i] * s + if o.is_finite() { o } else { 0.0 }
        })
    }

    /// A slope found along the placed point's axes, turned back to run along the mapping's.
    pub fn unturn(&self, g: [f64; 3]) -> [f64; 3] {
        let r = self.turn();
        std::array::from_fn(|j| (0..3).map(|i| r[i][j] * g[i]).sum())
    }

    /// The rotation as rows.
    fn turn(&self) -> [[f64; 3]; 3] {
        let [a, b, c, d] = self.rotation;
        if d == 0.0 || self.rotation.iter().any(|v| !v.is_finite()) {
            return [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]];
        }
        [
            [
                1.0 - 2.0 * (b * b + c * c),
                2.0 * (a * b + c * d),
                2.0 * (a * c - b * d),
            ],
            [
                2.0 * (a * b - c * d),
                1.0 - 2.0 * (a * a + c * c),
                2.0 * (b * c + a * d),
            ],
            [
                2.0 * (a * c + b * d),
                2.0 * (b * c - a * d),
                1.0 - 2.0 * (a * a + b * b),
            ],
        ]
    }

    /// Whether it has the shape a decoded texture has, so it's safe to evaluate.
    pub fn is_valid(&self) -> bool {
        (1..=COMPONENTS.len()).contains(&self.components.len())
            && self
                .components
                .iter()
                .all(|c| c.noise.is_valid() && c.phase.is_valid())
    }
}

/// Bryce's noise-space matrix (@0x5b06e0): rows scaled by `scales`, rotated by angles a, b
/// (degrees). Row-major: the kernel sees `M·p`.
pub fn rotation_matrix(a_deg: f64, b_deg: f64, scales: [f64; 3]) -> [f64; 9] {
    let (sa, ca) = a_deg.to_radians().sin_cos();
    let (sb, cb) = b_deg.to_radians().sin_cos();
    let [s0, s1, s2] = scales;
    [
        s0 * ca,
        s0 * sa * cb,
        -s0 * sa * sb,
        -s1 * sa,
        s1 * ca * cb,
        s1 * ca * sb,
        0.0,
        s2 * sb,
        s2 * cb,
    ]
}

/// Phase scales are stored in degrees of a full turn.
const PHASE_SCALE: f64 = 1.0 / 360.0;

impl Component {
    /// The matrix that takes a texture-space point into this component's noise space.
    ///
    /// Bryce works with float angles and scales but saves them truncated to ints, next to the
    /// matrix it built from the floats. The saved matrix is therefore the more exact one, and
    /// it is used when it agrees with the ints; otherwise the matrix is rebuilt from them.
    pub fn matrix(&self) -> [f64; 9] {
        let built = rotation_matrix(
            f64::from(self.angles[0]),
            f64::from(self.angles[1]),
            self.scales.map(f64::from),
        );
        pick(&self.stored_matrix, built, 1.0)
    }

    /// Call after changing the angles or scales: the saved matrices would otherwise still be
    /// preferred (see [`Component::matrix`]) and small changes would do nothing.
    pub fn rebuild_matrices(&mut self) {
        self.stored_matrix = rotation_matrix(
            f64::from(self.angles[0]),
            f64::from(self.angles[1]),
            self.scales.map(f64::from),
        );
        self.stored_phase_matrix = rotation_matrix(
            f64::from(self.phase_angles[0]) + 90.0,
            f64::from(self.phase_angles[1]),
            self.phase_scales.map(|s| f64::from(s) * PHASE_SCALE),
        );
    }

    /// The phase (domain displacement) matrix (@0x5b07e0): the first angle is offset by 90°.
    pub fn phase_matrix(&self) -> [f64; 9] {
        let built = rotation_matrix(
            f64::from(self.phase_angles[0]) + 90.0,
            f64::from(self.phase_angles[1]),
            self.phase_scales.map(|s| f64::from(s) * PHASE_SCALE),
        );
        pick(&self.stored_phase_matrix, built, PHASE_SCALE)
    }
}

/// Largest angle, in degrees, between a saved row and the one rebuilt from truncated angles.
const ROW_ANGLE_TOLERANCE: f64 = 3.0;

/// The saved matrix if it matches `built` up to the ints' truncation (row lengths within
/// `step`, directions within a few degrees), else `built`.
fn pick(saved: &[f64; 9], built: [f64; 9], step: f64) -> [f64; 9] {
    let row = |m: &[f64; 9], r: usize| [m[3 * r], m[3 * r + 1], m[3 * r + 2]];
    let len = |v: [f64; 3]| (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    let cos_tol = ROW_ANGLE_TOLERANCE.to_radians().cos();
    let agrees = saved.iter().all(|v| v.is_finite())
        && (0..3).all(|r| {
            let (a, b) = (row(saved, r), row(&built, r));
            let (la, lb) = (len(a), len(b));
            if (la - lb).abs() > step * (1.0 + 1e-6) {
                return false;
            }
            // Short rows lose their direction to truncation; their length check is enough.
            la < step
                || lb < step
                || (a[0] * b[0] + a[1] * b[1] + a[2] * b[2]) / (la * lb) >= cos_tol
        });
    if agrees { *saved } else { built }
}

fn word(w: usize) -> usize {
    BLOCK + 4 * w
}

fn rgb(c: u32) -> [u8; 3] {
    [(c >> 16) as u8, (c >> 8) as u8, c as u8]
}

impl Texture {
    pub fn decode(data: &[u8]) -> Result<Self> {
        let p = Payload::new("C3dTexture", data, LEN)?;
        p.expect_version(BASE, &[1])?;
        p.expect_version(BLOCK, &[1])?;
        let int = |w: usize| p.u32(word(w)) as i32 as f32;
        let filter = |w: usize| Filter {
            kind: p.u32(word(w)),
            n: p.u32(word(w + 1)) as i32,
            a: p.f32(word(w + 2)),
            b: p.f32(word(w + 3)),
        };
        let map = |w: usize| ColorMap {
            mode: p.u32(word(w)),
            word: p.u32(word(w + 1)),
            colors: std::array::from_fn(|i| rgb(p.u32(word(w + 2 + i)))),
        };
        let matrix = |w: usize| -> [f64; 9] { std::array::from_fn(|i| p.f64(word(w + 2 * i))) };
        let component = |base: usize| {
            let k = |i: usize| base + i;
            Component {
                outputs: p.u32(word(k(0))),
                bump_setting: p.u32(word(k(1))),
                noise: Noise::from_word(p.u32(word(k(2)))),
                angles: [int(k(3)), int(k(4))],
                scales: [int(k(5)), int(k(6)), int(k(7))],
                phase: Noise::from_word(p.u32(word(k(8)))),
                phase_amplitude: int(k(9)),
                phase_angles: [int(k(10)), int(k(11))],
                phase_scales: [int(k(12)), int(k(13)), int(k(14))],
                filter: filter(k(15)),
                map: map(k(19)),
                stored_matrix: matrix(k(24)),
                stored_phase_matrix: matrix(k(46)),
            }
        };
        // Bryce only ever uses 1–3 components; clamp so a damaged count can't index past C.
        let count = (p.u32(word(1)) as usize).clamp(1, COMPONENTS.len());
        let combination = |i: usize| Combination {
            mode: p.u32(word(3 + i)),
            color: p.u32(word(0x100 + i)),
            bump: p.u32(word(0x102 + i)),
            alpha: p.u32(word(0x104 + i)),
        };
        debug_assert_eq!(COMPONENTS[1] - COMPONENTS[0], COMPONENT_WORDS);
        Ok(Self {
            name: p.object_name(),
            mapping: p.u32(BASE + 4),
            mirrored: p.u32(BASE + 8) & 1 != 0,
            scale: std::array::from_fn(|i| p.f64(BASE + 0xc + 8 * i)),
            offset: std::array::from_fn(|i| p.f64(OFFSET + 8 * i)),
            rotation: std::array::from_fn(|i| p.f64(ROTATION + 8 * i)),
            outputs: p.u32(word(2)),
            warp: Warp {
                noise: Noise::from_word(p.u32(word(5))),
                amplitude: int(6) as i32,
                angles: [int(7) as i32, int(8) as i32],
                scales: [int(9) as i32, int(10) as i32, int(11) as i32],
                stored_matrix: matrix(0xea),
            },
            components: COMPONENTS[..count].iter().map(|&b| component(b)).collect(),
            combine: [combination(0), combination(1)],
            final_filter: filter(12),
            final_map: map(16),
            finish: p.u32(word(0x106)),
            color_space: p.u32(word(0x107)),
        })
    }
}

/// One entry of a `.brt` texture library.
#[derive(Debug, Clone, PartialEq)]
pub struct TexturePreset {
    pub id: u32,
    pub name: String,
    pub texture: Texture,
    /// Bryce's flat render of the texture (`txtprevcimage`, 96 × 96).
    pub preview: Option<Preview>,
}

/// Reads every preset in a `.brt` texture library.
pub fn read_library(file: &CcmfFile) -> Result<Vec<TexturePreset>> {
    let resources = file.resources()?;
    let find = |ty: &str, id: u32| resources.iter().find(|r| r.type_name == ty && r.id == id);
    let mut out = Vec::new();
    for r in resources.iter().filter(|r| r.type_name == "C3dTexture") {
        let texture = Texture::decode(&file.resource_data(r)?)?;
        let name = match find("txtpresetdesc", r.id) {
            Some(d) => crate::material::preset_name(&file.resource_data(d)?),
            None => String::new(),
        };
        let name = if name.is_empty() {
            texture.name.trim().to_owned()
        } else {
            name
        };
        let preview = match find("txtprevcimage", r.id) {
            Some(i) => Some(Preview::decode(
                &file.resource_data(i)?,
                preview::SWATCH_SIZE,
            )?),
            None => None,
        };
        out.push(TexturePreset {
            id: r.id,
            name,
            texture,
            preview,
        });
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn placing_a_point_turns_scales_then_moves_it() {
        let plain = Texture {
            scale: [2.0, 0.0, 1.0],
            ..Default::default()
        };
        assert_eq!(plain.place([1.0, 2.0, 3.0]), [2.0, 2.0, 3.0]);
        // Half a turn about y flips x and z.
        let turned = Texture {
            rotation: [0.0, 1.0, 0.0, 1e-12],
            offset: [10.0, 0.0, 0.0],
            ..plain.clone()
        };
        let at = turned.place([1.0, 2.0, 3.0]);
        for (got, want) in at.iter().zip([8.0, 2.0, -3.0]) {
            assert!((got - want).abs() < 1e-9, "{at:?}");
        }
        // Any rotation is undone for slopes.
        let tilted = Texture {
            scale: [1.0; 3],
            rotation: [-0.365, 0.194, -0.263, 0.8719],
            ..Default::default()
        };
        let back = tilted.unturn(tilted.place([1.0, 2.0, 3.0]));
        for (got, want) in back.iter().zip([1.0, 2.0, 3.0]) {
            assert!((got - want).abs() < 1e-3, "{back:?}");
        }
    }

    #[test]
    fn a_small_change_takes_effect_once_the_matrices_are_rebuilt() {
        let mut c = Component {
            scales: [20.0; 3],
            ..Default::default()
        };
        c.rebuild_matrices();
        let before = c.matrix();
        c.scales = [20.5; 3];
        assert_eq!(c.matrix(), before, "the saved matrix still wins");
        c.rebuild_matrices();
        assert_ne!(c.matrix(), before);
    }

    /// A texture payload with two components, in either byte order.
    fn payload(big_endian: bool) -> Vec<u8> {
        let mut d = vec![0u8; LEN];
        let put = |d: &mut [u8], o: usize, v: u32| {
            let b = if big_endian {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            };
            d[o..o + 4].copy_from_slice(&b);
        };
        let put64 = |d: &mut [u8], o: usize, v: f64| {
            let b = if big_endian {
                v.to_be_bytes()
            } else {
                v.to_le_bytes()
            };
            d[o..o + 8].copy_from_slice(&b);
        };
        put(&mut d, 0, if big_endian { 0 } else { 1 });
        d[8..12].copy_from_slice(b"Tex\0");
        put(&mut d, BASE, 1);
        put(&mut d, BASE + 4, 2);
        put64(&mut d, BASE + 0xc, 0.25);
        put64(&mut d, BASE + 0x14, 0.5);
        put64(&mut d, BASE + 0x1c, 1.0);
        let w = |i: usize| word(i);
        put(&mut d, w(0), 1);
        put(&mut d, w(1), 2);
        put(&mut d, w(2), OUT_ALPHA | OUT_COLOR);
        put(&mut d, w(3), 6);
        put(&mut d, w(4), 9);
        // The warp: RND Continuous, 2D, mode 1, detail 4.
        put(&mut d, w(5), ((10 + 4) << 8) | (6 << 2) | 1);
        for (i, v) in [200, 30, 45, 51, 52, 53].into_iter().enumerate() {
            put(&mut d, w(6 + i), v);
        }
        put64(&mut d, w(0xea), 1.5);
        put(&mut d, w(12), 7);
        put(&mut d, w(14), 2.5f32.to_bits());
        put(&mut d, w(16), 4);
        put(&mut d, w(18), 0x00_12_34_56);
        put(&mut d, w(0x100), 1);
        put(&mut d, w(0x102), 2);
        put(&mut d, w(0x104), 3);
        put(&mut d, w(0x106), 5);
        put(&mut d, w(0x107), 2);
        let a = COMPONENTS[0];
        put(&mut d, w(a), OUT_COLOR | OUT_BUMP);
        // RND Continuous, 3D, mode 5, detail 3.
        put(&mut d, w(a + 2), ((5 * 10 + 3) << 8) | (6 << 2) | 2);
        put(&mut d, w(a + 3), (-30i32) as u32);
        put(&mut d, w(a + 4), 90);
        for (i, s) in [70, 55, 80].into_iter().enumerate() {
            put(&mut d, w(a + 5 + i), s);
        }
        put(&mut d, w(a + 8), (1 << 8) | (1 << 2));
        put(&mut d, w(a + 9), 10);
        put(&mut d, w(a + 15), 12);
        put(&mut d, w(a + 16), (-3i32) as u32);
        put(&mut d, w(a + 17), 0.5f32.to_bits());
        put(&mut d, w(a + 18), (-0.25f32).to_bits());
        put(&mut d, w(a + 19), 6);
        put(&mut d, w(a + 21), 0x00_ff_00_00);
        put(&mut d, w(a + 22), 0x00_00_ff_00);
        put(&mut d, w(a + 23), 0x00_00_00_ff);
        put64(&mut d, w(a + 24), 70.0);
        put(&mut d, w(COMPONENTS[1]), OUT_ALPHA);
        // Component C holds junk: only `count` components are read.
        put(&mut d, w(COMPONENTS[2]), 0xdead_beef);
        d
    }

    #[test]
    fn decodes_every_field_in_both_byte_orders() {
        for be in [false, true] {
            let t = Texture::decode(&payload(be)).unwrap();
            assert_eq!(t.name, "Tex");
            assert_eq!(t.mapping, 2);
            assert_eq!(t.scale, [0.25, 0.5, 1.0]);
            assert_eq!(t.outputs, OUT_ALPHA | OUT_COLOR);
            assert_eq!(t.components.len(), 2);
            assert_eq!(
                t.combine,
                [
                    Combination {
                        mode: 6,
                        color: 1,
                        bump: 2,
                        alpha: 3
                    },
                    Combination {
                        mode: 9,
                        ..Default::default()
                    }
                ]
            );
            assert_eq!(t.final_filter.kind, 7);
            assert_eq!(t.final_filter.a, 2.5);
            assert_eq!(t.final_map.mode, 4);
            assert_eq!(t.final_map.colors[0], [0x12, 0x34, 0x56]);
            assert_eq!((t.finish, t.color_space), (5, 2));
            let warp = Warp {
                noise: Noise {
                    kernel: 6,
                    dims: 1,
                    mode: 1,
                    detail: 4,
                },
                amplitude: 200,
                angles: [30, 45],
                scales: [51, 52, 53],
                stored_matrix: {
                    let mut m = [0.0; 9];
                    m[0] = 1.5;
                    m
                },
            };
            assert_eq!(t.warp, warp);
            let a = &t.components[0];
            assert_eq!(a.outputs, OUT_COLOR | OUT_BUMP);
            assert_eq!(
                a.noise,
                Noise {
                    kernel: 6,
                    dims: 2,
                    mode: 5,
                    detail: 3
                }
            );
            assert_eq!(a.angles, [-30.0, 90.0]);
            assert_eq!(a.scales, [70.0, 55.0, 80.0]);
            assert_eq!(
                a.phase,
                Noise {
                    kernel: 1,
                    dims: 0,
                    mode: 0,
                    detail: 1
                }
            );
            assert_eq!(a.phase_amplitude, 10.0);
            assert_eq!(
                a.filter,
                Filter {
                    kind: 12,
                    n: -3,
                    a: 0.5,
                    b: -0.25
                }
            );
            assert_eq!(a.map.mode, 6);
            assert_eq!(a.map.colors, [[255, 0, 0], [0, 255, 0], [0, 0, 255]]);
            assert_eq!(a.stored_matrix[0], 70.0);
            assert_eq!(t.components[1].outputs, OUT_ALPHA);
        }
    }

    #[test]
    fn matrices_follow_bryce() {
        // Values Bryce saved for "Waves" (a = 0, b = 90, scales 70, 55, 80).
        let m = rotation_matrix(0.0, 90.0, [70.0, 55.0, 80.0]);
        let want = [70.0, 0.0, 0.0, 0.0, 0.0, 55.0, 0.0, 80.0, 0.0];
        assert!(
            m.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-9),
            "{m:?}"
        );
        // And a phase matrix from "wavenice": angles (0, 80), scales 177.
        let c = Component {
            phase_angles: [0.0, 80.0],
            phase_scales: [177.0; 3],
            stored_phase_matrix: [f64::NAN; 9],
            ..Default::default()
        };
        let want = [0.0, 0.0854, -0.4842, -0.4917, 0.0, 0.0, 0.0, 0.4842, 0.0854];
        let m = c.phase_matrix();
        assert!(
            m.iter().zip(want).all(|(a, b)| (a - b).abs() < 1e-4),
            "{m:?}"
        );
    }

    #[test]
    fn the_saved_matrix_is_used_when_it_agrees() {
        let built = rotation_matrix(10.0, 20.0, [2.0, 3.0, 4.0]);
        // Bryce's floats were 10.4°, 20.7° and scales 2.6, 3.2, 4.9.
        let saved = rotation_matrix(10.4, 20.7, [2.6, 3.2, 4.9]);
        let c = Component {
            angles: [10.0, 20.0],
            scales: [2.0, 3.0, 4.0],
            stored_matrix: saved,
            ..Default::default()
        };
        assert_eq!(c.matrix(), saved);
        // A saved matrix that doesn't fit the ints (junk, or a stale copy) is rebuilt.
        for junk in [
            [f64::NAN; 9],
            [0.0; 9],
            rotation_matrix(80.0, 20.0, [2.0, 3.0, 4.0]),
        ] {
            let c = Component {
                stored_matrix: junk,
                ..c
            };
            assert_eq!(c.matrix(), built);
        }
    }

    #[test]
    fn the_warp_matrix_turns_the_first_angle_and_is_rebuilt_when_not_saved() {
        let warp = Warp {
            angles: [30, 45],
            scales: [51, 51, 51],
            stored_matrix: [f64::NAN; 9],
            ..Default::default()
        };
        assert_eq!(
            warp.matrix(),
            rotation_matrix(120.0, 45.0, [51.0, 51.0, 51.0])
        );
    }

    #[test]
    fn component_count_is_clamped() {
        let mut d = payload(false);
        d[word(1)..word(1) + 4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(Texture::decode(&d).unwrap().components.len(), 3);
        d[word(1)..word(1) + 4].copy_from_slice(&0u32.to_le_bytes());
        assert_eq!(Texture::decode(&d).unwrap().components.len(), 1);
    }

    #[test]
    fn noise_words_unpack() {
        let n = Noise::from_word(((12 * 10 + 9) << 8) | (26 << 2) | 1);
        assert_eq!((n.kernel, n.dims, n.mode, n.detail), (26, 1, 12, 9));
        assert_eq!(Noise::from_word(0), Noise::default());
    }

    #[test]
    fn bad_payloads_are_errors() {
        assert!(Texture::decode(&[]).is_err());
        assert!(Texture::decode(&payload(false)[..LEN - 1]).is_err());
        let mut d = payload(false);
        d[BLOCK] = 7; // texture block version
        assert!(Texture::decode(&d).is_err());
        let mut d = payload(false);
        d[0] = 9; // byte-order marker
        assert!(Texture::decode(&d).is_err());
    }

    #[test]
    fn a_mirrored_coordinate_runs_up_and_back() {
        for (x, want) in [
            (0.0, 0.0),
            (0.25, 0.25),
            (1.25, 0.75),
            (2.25, 0.25),
            (-0.25, 0.25),
            (-1.25, 0.75),
            (1.0, 0.99),
        ] {
            assert!((mirror(x) - want).abs() < 1e-12, "{x}");
        }
    }
}
