//! ASCII DXF mesh reader: `3DFACE` entities (all the CD's DXF models use only these).

use thiserror::Error;

#[derive(Debug, Error)]
pub enum DxfError {
    #[error("not an ASCII DXF file")]
    NotDxf,
    #[error("no 3DFACE entities found")]
    Empty,
}

/// A triangle soup. Coordinates are as stored in the file (DXF is Z-up).
pub struct DxfMesh {
    pub positions: Vec<[f32; 3]>,
    /// AutoCAD colour index per triangle (256 = BYLAYER).
    pub colors: Vec<u16>,
    /// Layer index per triangle, into `layers`.
    pub layer: Vec<u32>,
    pub layers: Vec<String>,
}

pub fn parse(data: &[u8]) -> Result<DxfMesh, DxfError> {
    let text = String::from_utf8_lossy(data);
    let mut lines = text.split(['\n', '\r']).filter(|l| !l.is_empty());
    let mut pairs = Vec::new();
    while let (Some(code), Some(value)) = (lines.next(), lines.next()) {
        let Ok(code) = code.trim().parse::<i32>() else {
            return Err(DxfError::NotDxf);
        };
        pairs.push((code, value.trim()));
    }
    let mut out = DxfMesh {
        positions: Vec::new(),
        colors: Vec::new(),
        layer: Vec::new(),
        layers: Vec::new(),
    };
    let mut i = 0;
    while i < pairs.len() {
        if pairs[i] != (0, "3DFACE") {
            i += 1;
            continue;
        }
        i += 1;
        let mut v = [[0f32; 3]; 4];
        let (mut color, mut layer) = (256u16, "0");
        while i < pairs.len() && pairs[i].0 != 0 {
            let (code, val) = pairs[i];
            match code {
                8 => layer = val,
                62 => color = val.parse::<i32>().unwrap_or(256).clamp(0, 256) as u16,
                10..=13 | 20..=23 | 30..=33 => {
                    if let Ok(f) = val.parse::<f32>() {
                        v[(code % 10) as usize][(code / 10 - 1) as usize] = f;
                    }
                }
                _ => {}
            }
            i += 1;
        }
        if v.iter().flatten().any(|c| !c.is_finite()) {
            continue;
        }
        let li = match out.layers.iter().position(|l| l == layer) {
            Some(p) => p,
            None => {
                out.layers.push(layer.to_owned());
                out.layers.len() - 1
            }
        } as u32;
        let tris: &[[usize; 3]] = if v[2] == v[3] {
            &[[0, 1, 2]]
        } else {
            &[[0, 1, 2], [0, 2, 3]]
        };
        for t in tris {
            out.positions.extend(t.iter().map(|&k| v[k]));
            out.colors.push(color);
            out.layer.push(li);
        }
    }
    if out.positions.is_empty() {
        return Err(DxfError::Empty);
    }
    Ok(out)
}

/// The standard AutoCAD palette colours 1–9; other indices map to a neutral grey.
pub fn aci_rgb(index: u16) -> [f32; 3] {
    match index {
        1 => [1.0, 0.0, 0.0],
        2 => [1.0, 1.0, 0.0],
        3 => [0.0, 1.0, 0.0],
        4 => [0.0, 1.0, 1.0],
        5 => [0.0, 0.0, 1.0],
        6 => [1.0, 0.0, 1.0],
        8 => [0.5, 0.5, 0.5],
        9 => [0.75, 0.75, 0.75],
        _ => [0.8, 0.8, 0.8],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quads_and_triangles() {
        let src = "0\r\nSECTION\r\n2\r\nENTITIES\r\n0\r\n3DFACE\r\n8\r\nbody\r\n62\r\n1\r\n\
                   10\r\n0\r\n20\r\n0\r\n30\r\n0\r\n11\r\n1\r\n21\r\n0\r\n31\r\n0\r\n\
                   12\r\n1\r\n22\r\n1\r\n32\r\n0\r\n13\r\n0\r\n23\r\n1\r\n33\r\n0\r\n\
                   0\r\n3DFACE\r\n10\r\n0\r\n20\r\n0\r\n30\r\n1\r\n11\r\n1\r\n21\r\n0\r\n31\r\n1\r\n\
                   12\r\n1\r\n22\r\n1\r\n32\r\n1\r\n13\r\n1\r\n23\r\n1\r\n33\r\n1\r\n0\r\nEOF\r\n";
        let m = parse(src.as_bytes()).unwrap();
        assert_eq!(m.positions.len(), 9);
        assert_eq!(m.colors, [1, 1, 256]);
        assert_eq!(m.layers, ["body", "0"]);
        assert_eq!(m.positions[5], [0.0, 1.0, 0.0]);
    }

    #[test]
    fn rejects_non_dxf() {
        assert!(parse(b"hello\nworld\n").is_err());
        assert!(parse(b"").is_err());
    }
}
