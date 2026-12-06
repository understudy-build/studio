use std::fs;
use std::path::{Path, PathBuf};

use thiserror::Error;

#[derive(Debug, Error)]
pub enum HdriError {
    #[error("failed to read HDRI file {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid RGBE header: {0}")]
    InvalidHeader(String),
    #[error("unexpected end of RGBE data")]
    Truncated,
}

#[derive(Debug, Clone)]
pub struct HdriImage {
    pub width: u32,
    pub height: u32,
    /// Packed IEEE-754 binary16 RGBA pixels ready for `wgpu::TextureFormat::Rgba16Float`.
    pub rgba16f: Vec<u16>,
}

impl HdriImage {
    pub fn load(path: &Path) -> Result<Self, HdriError> {
        let bytes = fs::read(path).map_err(|source| HdriError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_rgbe_bytes(&bytes)
    }

    /// Generates a calm neutral studio fallback environment (for unit tests without downloading 25MB).
    pub fn synthetic_studio(width: u32, height: u32) -> Self {
        let mut rgba16f = Vec::with_capacity((width * height * 4) as usize);
        let one = f32_to_f16(1.0);
        for y in 0..height {
            let v = y as f32 / height.max(1) as f32;
            let lum = 0.08 + 0.14 * (1.0 - v);
            let r = f32_to_f16(lum * 1.04);
            let g = f32_to_f16(lum);
            let b = f32_to_f16(lum * 0.96);
            for _ in 0..width {
                rgba16f.extend_from_slice(&[r, g, b, one]);
            }
        }
        Self {
            width,
            height,
            rgba16f,
        }
    }

    /// Pure-Rust Radiance RGBE (`.hdr`) decoder supporting both RLE and uncompressed scanlines.
    pub fn from_rgbe_bytes(bytes: &[u8]) -> Result<Self, HdriError> {
        let mut pos = 0usize;
        let read_line = |pos: &mut usize| -> Result<String, HdriError> {
            let start = *pos;
            while *pos < bytes.len() && bytes[*pos] != b'\n' {
                *pos += 1;
            }
            if *pos >= bytes.len() {
                return Err(HdriError::Truncated);
            }
            let mut end = *pos;
            if end > start && bytes[end - 1] == b'\r' {
                end -= 1;
            }
            *pos += 1;
            Ok(String::from_utf8_lossy(&bytes[start..end]).into_owned())
        };

        // Read header until blank line
        loop {
            let line = read_line(&mut pos)?;
            if line.is_empty() {
                break;
            }
        }

        // Parse resolution string: `-Y <height> +X <width>`
        let dim_line = read_line(&mut pos)?;
        let parts: Vec<&str> = dim_line.split_whitespace().collect();
        if parts.len() != 4 || parts[0] != "-Y" || parts[2] != "+X" {
            return Err(HdriError::InvalidHeader(dim_line));
        }
        let height: u32 = parts[1]
            .parse()
            .map_err(|_| HdriError::InvalidHeader(dim_line.clone()))?;
        let width: u32 = parts[3]
            .parse()
            .map_err(|_| HdriError::InvalidHeader(dim_line.clone()))?;

        let w = width as usize;
        let h = height as usize;
        let mut rgba16f = vec![0u16; w * h * 4];
        let mut scanline = vec![0u8; w * 4];
        let one_f16 = f32_to_f16(1.0);

        for y in 0..h {
            if pos + 4 > bytes.len() {
                return Err(HdriError::Truncated);
            }
            let b0 = bytes[pos];
            let b1 = bytes[pos + 1];
            let b2 = bytes[pos + 2];
            let b3 = bytes[pos + 3];
            let rle_width = ((b2 as usize) << 8) | (b3 as usize);

            if b0 == 2 && b1 == 2 && rle_width == w {
                pos += 4;
                for c in 0..4 {
                    let mut x = 0usize;
                    while x < w {
                        if pos >= bytes.len() {
                            return Err(HdriError::Truncated);
                        }
                        let code = bytes[pos] as usize;
                        pos += 1;
                        if code > 128 {
                            let count = code - 128;
                            if pos >= bytes.len() || x + count > w {
                                return Err(HdriError::Truncated);
                            }
                            let val = bytes[pos];
                            pos += 1;
                            for _ in 0..count {
                                scanline[x * 4 + c] = val;
                                x += 1;
                            }
                        } else {
                            let count = code;
                            if pos + count > bytes.len() || x + count > w {
                                return Err(HdriError::Truncated);
                            }
                            for _ in 0..count {
                                scanline[x * 4 + c] = bytes[pos];
                                pos += 1;
                                x += 1;
                            }
                        }
                    }
                }
            } else {
                let len = w * 4;
                if pos + len > bytes.len() {
                    return Err(HdriError::Truncated);
                }
                scanline.copy_from_slice(&bytes[pos..pos + len]);
                pos += len;
            }

            let row_off = y * w * 4;
            for x in 0..w {
                let i = x * 4;
                let e = scanline[i + 3];
                if e > 0 {
                    let scale = 2.0_f32.powi(e as i32 - 136);
                    rgba16f[row_off + i] = f32_to_f16(scanline[i] as f32 * scale);
                    rgba16f[row_off + i + 1] = f32_to_f16(scanline[i + 1] as f32 * scale);
                    rgba16f[row_off + i + 2] = f32_to_f16(scanline[i + 2] as f32 * scale);
                }
                rgba16f[row_off + i + 3] = one_f16;
            }
        }

        Ok(Self {
            width,
            height,
            rgba16f,
        })
    }
}

/// Converts finite non-negative or signed `f32` to IEEE-754 binary16 bits (clamped to max finite half).
pub fn f32_to_f16(val: f32) -> u16 {
    let bits = val.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff) as i32;
    let mant = bits & 0x007f_ffff;

    if exp == 255 {
        return sign | 0x7bff; // clamp Inf/NaN to max finite f16 (65504) for safe HDR filtering
    }
    let half_exp = exp - 127 + 15;
    if half_exp >= 31 {
        return sign | 0x7bff;
    }
    if half_exp <= 0 {
        if half_exp < -10 {
            return sign;
        }
        let m = (mant | 0x0080_0000) >> (1 - half_exp + 13);
        return sign | (m as u16);
    }
    sign | ((half_exp as u16) << 10) | ((mant >> 13) as u16)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_uncompressed_rgbe_bytes() {
        let mut data = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 1 +X 2\n".to_vec();
        // Pixel 0: (128, 128, 128, 129) -> 128 * 2^(129-136) = 1.0
        data.extend_from_slice(&[128, 128, 128, 129]);
        // Pixel 1: black
        data.extend_from_slice(&[0, 0, 0, 0]);
        let hdr = HdriImage::from_rgbe_bytes(&data).unwrap();
        assert_eq!((hdr.width, hdr.height), (2, 1));
        assert_eq!(hdr.rgba16f[0], f32_to_f16(1.0));
        assert_eq!(hdr.rgba16f[4], 0);
    }
}
