//! Lattice-noise lookup tables compatible with Bryce's `CMath` (Axiom.dll).
//!
//! Bryce builds four 256-entry tables at start-up (`CMath::Initialize`):
//! - `uiun`: a byte permutation, used as the lattice hash;
//! - `urgn`: `2f − 3f² + 2f³` for `f = i/255` (values in 0..1, clustered around 0.5);
//! - `urun`: `uiun[i] / 255` (uniform 0..1);
//! - `srgn`: `urgn[i] − 0.5` (signed).
//!
//! `uiun` and `urgn` are shuffled together by a 256-byte seed table (`noise32_` in Axiom.dll).
//! That seed is MetaTools data, so it is not in this repository: the importer reads it from the
//! user's own copy ([`Tables::from_seed`]). [`Tables::fallback`] gives tables of the same shape
//! from our own seed, for users without the CD (looks alike, not pixel-identical).

/// Entries per table, plus 4 wrap-around copies so `i + 1..=3` lookups never bounds-check.
const PAD: usize = 260;

#[derive(Clone)]
pub struct Tables {
    uiun: [u8; PAD],
    urun: [f32; PAD],
    urgn: [f32; PAD],
    srgn: [f32; PAD],
}

/// Bryce's float constant for 1/255 (stored as an `f32`).
const INV255: f32 = 1.0 / 255.0;

impl Tables {
    /// Reproduces `CMath::Initialize` from the 256-byte shuffle seed.
    pub fn from_seed(seed: &[u8; 256]) -> Self {
        let mut uiun = [0u8; PAD];
        let mut urgn = [0f32; PAD];
        for i in 0..256 {
            uiun[i] = i as u8;
            // x87 computes in extended precision and rounds once on store; f64 is close enough
            // that the f32 results match for these inputs.
            let f = f64::from(i as f32) * f64::from(INV255);
            urgn[i] = (2.0 * f - (3.0 - 2.0 * f) * f * f) as f32;
        }
        for (i, &j) in seed.iter().enumerate() {
            let j = j as usize;
            uiun.swap(i, j);
            urgn.swap(i, j);
        }
        let mut urun = [0f32; PAD];
        let mut srgn = [0f32; PAD];
        for i in 0..256 {
            urun[i] = (f64::from(uiun[i]) * f64::from(INV255)) as f32;
            srgn[i] = urgn[i] - 0.5;
        }
        for i in 256..PAD {
            uiun[i] = uiun[i - 256];
            urun[i] = urun[i - 256];
            urgn[i] = urgn[i - 256];
            srgn[i] = srgn[i - 256];
        }
        Self {
            uiun,
            urun,
            urgn,
            srgn,
        }
    }

    /// Tables from vybe3d's own seed (xorshift32). Same statistics as Bryce's, different pattern.
    pub fn fallback() -> Self {
        let mut s = 0x9E37_79B9u32;
        let mut seed = [0u8; 256];
        for b in &mut seed {
            s ^= s << 13;
            s ^= s >> 17;
            s ^= s << 5;
            *b = (s >> 24) as u8;
        }
        Self::from_seed(&seed)
    }

    #[inline]
    fn h1(&self, a: u32) -> usize {
        self.uiun[(a & 0xff) as usize] as usize
    }
    #[inline]
    fn h2(&self, a: u32, b: u32) -> usize {
        self.uiun[(self.h1(a) + b as usize) & 0xff] as usize
    }
    #[inline]
    fn i2(&self, a: u32, b: u32) -> usize {
        (self.h1(a) + b as usize) & 0xff
    }
    #[inline]
    fn i3(&self, a: u32, b: u32, c: u32) -> usize {
        (self.h2(a, b) + c as usize) & 0xff
    }

    /// `uiunoise_`: hashed byte.
    pub fn uiu(&self, a: u32) -> u8 {
        self.uiun[(a & 0xff) as usize]
    }
    pub fn uiu2(&self, a: u32, b: u32) -> u8 {
        self.uiun[self.i2(a, b)]
    }
    pub fn uiu3(&self, a: u32, b: u32, c: u32) -> u8 {
        self.uiun[self.i3(a, b, c)]
    }
    /// `urunoise_`: uniform 0..1.
    pub fn uru(&self, a: u32) -> f32 {
        self.urun[(a & 0xff) as usize]
    }
    pub fn uru2(&self, a: u32, b: u32) -> f32 {
        self.urun[self.i2(a, b)]
    }
    pub fn uru3(&self, a: u32, b: u32, c: u32) -> f32 {
        self.urun[self.i3(a, b, c)]
    }
    /// `urgnoise_`: 0..1, centre-weighted.
    pub fn urg(&self, a: u32) -> f32 {
        self.urgn[(a & 0xff) as usize]
    }
    pub fn urg2(&self, a: u32, b: u32) -> f32 {
        self.urgn[self.i2(a, b)]
    }
    pub fn urg3(&self, a: u32, b: u32, c: u32) -> f32 {
        self.urgn[self.i3(a, b, c)]
    }
    /// `srgnoise_`: −0.5..0.5, centre-weighted.
    pub fn srg(&self, a: u32) -> f32 {
        self.srgn[(a & 0xff) as usize]
    }
    pub fn srg2(&self, a: u32, b: u32) -> f32 {
        self.srgn[self.i2(a, b)]
    }
    pub fn srg3(&self, a: u32, b: u32, c: u32) -> f32 {
        self.srgn[self.i3(a, b, c)]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_are_well_formed() {
        let t = Tables::fallback();
        let mut seen = [false; 256];
        for i in 0..256 {
            seen[t.uiun[i] as usize] = true;
            // Bryce's f32 1/255 is slightly high, so the top entry is one ulp above 1.0 (as in Bryce).
            assert!((-1e-6..=1.0 + 1e-6).contains(&t.urgn[i]));
            assert!((t.srgn[i] - (t.urgn[i] - 0.5)).abs() < 1e-7);
            assert!((t.urun[i] - f32::from(t.uiun[i]) / 255.0).abs() < 1e-6);
        }
        assert!(seen.iter().all(|&s| s), "uiun must stay a permutation");
        assert_eq!(t.uiun[256..], t.uiun[..4]);
    }

    #[test]
    fn curve_endpoints() {
        let t = Tables::from_seed(&[0; 256]); // seed of zeros still permutes
        let mut v: Vec<f32> = t.urgn[..256].to_vec();
        v.sort_by(f32::total_cmp);
        assert_eq!(v[0], 0.0);
        assert!((v[255] - 1.0).abs() < 1e-6);
    }

    #[test]
    fn hashes_wrap_like_bryce() {
        let t = Tables::fallback();
        assert_eq!(t.uiu2(3, 300), t.uiun[(t.uiun[3] as usize + 300) & 0xff]);
        assert_eq!(t.uiu3(1, 2, 3), t.uiu(u32::from(t.uiu2(1, 2)) + 3));
        assert_eq!(t.srg3(256 + 7, 2, 3), t.srg3(7, 2, 3));
    }
}
