//! PKWARE Data Compression Library "explode".
//!
//! ALTERED SOURCE: this is a Rust port of `blast.c` from zlib's `contrib/blast`, not the
//! original software. Unlike the rest of vybe3d (MIT OR Apache-2.0), this file stays under
//! the original zlib license, reproduced below as that license requires.

// blast.h/blast.c -- decompress PKWare Data Compression Library (DCL) imploded data
// Copyright (C) 2003, 2012, 2013 Mark Adler
// version 1.3, 24 Aug 2013
//
// This software is provided 'as-is', without any express or implied
// warranty.  In no event will the author be held liable for any damages
// arising from the use of this software.
//
// Permission is granted to anyone to use this software for any purpose,
// including commercial applications, and to alter it and redistribute it
// freely, subject to the following restrictions:
//
// 1. The origin of this software must not be misrepresented; you must not
//    claim that you wrote the original software. If you use this software
//    in a product, an acknowledgment in the product documentation would be
//    appreciated but is not required.
// 2. Altered source versions must be plainly marked as such, and must not be
//    misrepresented as being the original software.
// 3. This notice may not be removed or altered from any source distribution.
//
// Mark Adler    madler@alumni.caltech.edu

use crate::Error;

const MAXBITS: usize = 13;

struct Bits<'a> {
    input: &'a [u8],
    pos: usize,
    buf: u32,
    cnt: u32,
}

impl Bits<'_> {
    fn bits(&mut self, need: u32) -> Result<u32, Error> {
        while self.cnt < need {
            let b = *self.input.get(self.pos).ok_or(Error::Truncated)?;
            self.pos += 1;
            self.buf |= u32::from(b) << self.cnt;
            self.cnt += 8;
        }
        let v = self.buf & ((1 << need) - 1);
        self.buf >>= need;
        self.cnt -= need;
        Ok(v)
    }
}

struct Huffman {
    count: [u16; MAXBITS + 1],
    symbol: Vec<u16>,
}

impl Huffman {
    /// Builds a canonical code from blast's run-length packed code-length table.
    fn new(rep: &[u8]) -> Self {
        let mut length = Vec::new();
        for &b in rep {
            let left = (b >> 4) + 1;
            length.extend(std::iter::repeat_n(b & 15, left as usize));
        }
        let mut count = [0u16; MAXBITS + 1];
        for &l in &length {
            count[l as usize] += 1;
        }
        let mut offs = [0u16; MAXBITS + 1];
        for len in 1..MAXBITS {
            offs[len + 1] = offs[len] + count[len];
        }
        let mut symbol = vec![0u16; length.len()];
        for (sym, &l) in length.iter().enumerate() {
            if l != 0 {
                symbol[offs[l as usize] as usize] = sym as u16;
                offs[l as usize] += 1;
            }
        }
        Self { count, symbol }
    }

    fn decode(&self, s: &mut Bits) -> Result<u16, Error> {
        let (mut code, mut first, mut index) = (0i32, 0i32, 0i32);
        for len in 1..=MAXBITS {
            code |= (s.bits(1)? ^ 1) as i32; // codes are stored bit-inverted
            let count = i32::from(self.count[len]);
            if code - count < first {
                return Ok(self.symbol[(index + (code - first)) as usize]);
            }
            index += count;
            first += count;
            first <<= 1;
            code <<= 1;
        }
        Err(Error::BadCode)
    }
}

const LITLEN: [u8; 98] = [
    11, 124, 8, 7, 28, 7, 188, 13, 76, 4, 10, 8, 12, 10, 12, 10, 8, 23, 8, 9, 7, 6, 7, 8, 7, 6, 55,
    8, 23, 24, 12, 11, 7, 9, 11, 12, 6, 7, 22, 5, 7, 24, 6, 11, 9, 6, 7, 22, 7, 11, 38, 7, 9, 8,
    25, 11, 8, 11, 9, 12, 8, 12, 5, 38, 5, 38, 5, 11, 7, 5, 6, 21, 6, 10, 53, 8, 7, 24, 10, 27, 44,
    253, 253, 253, 252, 252, 252, 13, 12, 45, 12, 45, 12, 61, 12, 45, 44, 173,
];
const LENLEN: [u8; 6] = [2, 35, 36, 53, 38, 23];
const DISTLEN: [u8; 7] = [2, 20, 53, 230, 247, 151, 248];
const BASE: [u16; 16] = [3, 2, 4, 5, 6, 7, 8, 9, 10, 12, 16, 24, 40, 72, 136, 264];
const EXTRA: [u8; 16] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 2, 3, 4, 5, 6, 7, 8];

/// Decompresses one complete DCL-imploded stream.
pub fn explode(input: &[u8], size_hint: usize) -> Result<Vec<u8>, Error> {
    let litcode = Huffman::new(&LITLEN);
    let lencode = Huffman::new(&LENLEN);
    let distcode = Huffman::new(&DISTLEN);
    let mut s = Bits {
        input,
        pos: 0,
        buf: 0,
        cnt: 0,
    };
    let lit = s.bits(8)?;
    if lit > 1 {
        return Err(Error::BadHeader);
    }
    let dict = s.bits(8)?;
    if !(4..=6).contains(&dict) {
        return Err(Error::BadHeader);
    }
    let mut out = Vec::with_capacity(size_hint);
    loop {
        if s.bits(1)? == 1 {
            let sym = lencode.decode(&mut s)? as usize;
            let len = BASE[sym] as usize + s.bits(u32::from(EXTRA[sym]))? as usize;
            if len == 519 {
                return Ok(out); // end-of-stream code
            }
            let low = if len == 2 { 2 } else { dict };
            let dist = ((distcode.decode(&mut s)? as usize) << low) + s.bits(low)? as usize + 1;
            if dist > out.len() {
                return Err(Error::DistanceTooFar);
            }
            let start = out.len() - dist;
            for i in 0..len {
                out.push(out[start + i]); // may overlap: byte-by-byte on purpose
            }
        } else {
            let b = if lit == 1 {
                litcode.decode(&mut s)? as u8
            } else {
                s.bits(8)? as u8
            };
            out.push(b);
        }
    }
}
