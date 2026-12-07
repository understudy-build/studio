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
    /// Mip LOD offset (`log2(source_width / width)`) subtracted when sampling pre-downsampled HDRIs.
    pub lod_bias: f32,
    /// Packed IEEE-754 binary16 RGBA pixels ready for `wgpu::TextureFormat::Rgba16Float`.
    pub rgba16f: Vec<u16>,
}

fn rgbe_exp_lut() -> [f32; 256] {
    let mut lut = [0.0_f32; 256];
    for (e, slot) in lut.iter_mut().enumerate().skip(1) {
        *slot = 2.0_f32.powi(i32::try_from(e).unwrap_or(255) - 136);
    }
    lut
}

impl HdriImage {
    /// Loads and decodes a Radiance RGBE (`.hdr`) file at full resolution.
    ///
    /// # Errors
    ///
    /// Returns [`HdriError`] if the file cannot be read or contains invalid/truncated RGBE data.
    pub fn load(path: &Path) -> Result<Self, HdriError> {
        let bytes = fs::read(path).map_err(|source| HdriError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_rgbe_bytes(&bytes)
    }

    /// Loads an `.hdr` file and box-downsamples by a power-of-two factor so width `<= max_width`,
    /// recording the exact `lod_bias` so mipmapped HDRI reflections match full resolution.
    ///
    /// # Errors
    ///
    /// Returns [`HdriError`] if the file cannot be read or contains invalid/truncated RGBE data.
    pub fn load_max_width(path: &Path, max_width: u32) -> Result<Self, HdriError> {
        let bytes = fs::read(path).map_err(|source| HdriError::Io {
            path: path.to_path_buf(),
            source,
        })?;
        Self::from_rgbe_bytes_max_width(&bytes, max_width)
    }

    /// Generates a calm neutral studio fallback environment (for unit tests without downloading 25MB).
    #[must_use]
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
            lod_bias: 0.0,
            rgba16f,
        }
    }

    /// Pure-Rust Radiance RGBE (`.hdr`) decoder supporting both RLE and uncompressed scanlines.
    ///
    /// # Errors
    ///
    /// Returns [`HdriError`] if the header is invalid or the scanline payload is truncated.
    pub fn from_rgbe_bytes(bytes: &[u8]) -> Result<Self, HdriError> {
        Self::from_rgbe_bytes_max_width(bytes, u32::MAX)
    }

    /// Decodes Radiance RGBE bytes and optionally box-downsamples by a power-of-two factor when
    /// `width > max_width` (recording `lod_bias = log2(factor)`).
    ///
    /// # Errors
    ///
    /// Returns [`HdriError`] if the header is invalid or the scanline payload is truncated.
    #[expect(
        clippy::too_many_lines,
        reason = "self-contained Radiance RGBE header parser, RLE decoder, and box downsampler"
    )]
    pub fn from_rgbe_bytes_max_width(bytes: &[u8], max_width: u32) -> Result<Self, HdriError> {
        let mut pos = 0_usize;
        let read_line = |cursor: &mut usize| -> Result<String, HdriError> {
            let start = *cursor;
            while *cursor < bytes.len() && bytes[*cursor] != b'\n' {
                *cursor += 1;
            }
            if *cursor >= bytes.len() {
                return Err(HdriError::Truncated);
            }
            let mut end = *cursor;
            if end > start && bytes[end - 1] == b'\r' {
                end -= 1;
            }
            *cursor += 1;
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
            .map_err(|err| HdriError::InvalidHeader(format!("{dim_line} ({err})")))?;
        let width: u32 = parts[3]
            .parse()
            .map_err(|err| HdriError::InvalidHeader(format!("{dim_line} ({err})")))?;

        let mut scale = 1_u32;
        while width / scale > max_width
            && (width / scale).is_multiple_of(2)
            && (height / scale).is_multiple_of(2)
        {
            scale *= 2;
        }

        let w = width as usize;
        let h = height as usize;
        let s = scale as usize;
        let out_w = w / s;
        let out_h = h / s;
        let mut rgba16f = vec![0_u16; out_w * out_h * 4];
        let mut channels = [vec![0_u8; w], vec![0_u8; w], vec![0_u8; w], vec![0_u8; w]];
        let mut accum = if s > 1 {
            vec![0.0_f32; out_w * 3]
        } else {
            Vec::new()
        };
        let exp_lut = rgbe_exp_lut();
        let one_f16 = f32_to_f16(1.0);
        let inv_area = 1.0 / (s * s) as f32;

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
                for ch in &mut channels {
                    let mut x = 0_usize;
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
                            ch[x..x + count].fill(val);
                            x += count;
                        } else {
                            let count = code;
                            if pos + count > bytes.len() || x + count > w {
                                return Err(HdriError::Truncated);
                            }
                            ch[x..x + count].copy_from_slice(&bytes[pos..pos + count]);
                            pos += count;
                            x += count;
                        }
                    }
                }
            } else {
                let len = w * 4;
                if pos + len > bytes.len() {
                    return Err(HdriError::Truncated);
                }
                let src = &bytes[pos..pos + len];
                for x in 0..w {
                    let i = x * 4;
                    channels[0][x] = src[i];
                    channels[1][x] = src[i + 1];
                    channels[2][x] = src[i + 2];
                    channels[3][x] = src[i + 3];
                }
                pos += len;
            }

            let [rc, gc, bc, ec] = &channels;
            if s == 1 {
                let row_off = y * w * 4;
                for x in 0..w {
                    let e = ec[x] as usize;
                    let dst = row_off + x * 4;
                    if e > 0 {
                        let sc = exp_lut[e];
                        rgba16f[dst] = f32_to_f16(f32::from(rc[x]) * sc);
                        rgba16f[dst + 1] = f32_to_f16(f32::from(gc[x]) * sc);
                        rgba16f[dst + 2] = f32_to_f16(f32::from(bc[x]) * sc);
                    }
                    rgba16f[dst + 3] = one_f16;
                }
            } else {
                for ox in 0..out_w {
                    let mut sr = 0.0_f32;
                    let mut sg = 0.0_f32;
                    let mut sb = 0.0_f32;
                    let x0 = ox * s;
                    for dx in 0..s {
                        let x = x0 + dx;
                        let sc = exp_lut[ec[x] as usize];
                        sr += f32::from(rc[x]) * sc;
                        sg += f32::from(gc[x]) * sc;
                        sb += f32::from(bc[x]) * sc;
                    }
                    let a = ox * 3;
                    accum[a] += sr;
                    accum[a + 1] += sg;
                    accum[a + 2] += sb;
                }
                if (y + 1) % s == 0 {
                    let oy = y / s;
                    let row_off = oy * out_w * 4;
                    for ox in 0..out_w {
                        let a = ox * 3;
                        let dst = row_off + ox * 4;
                        rgba16f[dst] = f32_to_f16(accum[a] * inv_area);
                        rgba16f[dst + 1] = f32_to_f16(accum[a + 1] * inv_area);
                        rgba16f[dst + 2] = f32_to_f16(accum[a + 2] * inv_area);
                        rgba16f[dst + 3] = one_f16;
                    }
                    accum.fill(0.0);
                }
            }
        }

        Ok(Self {
            width: out_w as u32,
            height: out_h as u32,
            lod_bias: (scale as f32).log2(),
            rgba16f,
        })
    }
}

/// Converts finite non-negative or signed `f32` to IEEE-754 binary16 bits (clamped to max finite half).
#[must_use]
pub const fn f32_to_f16(val: f32) -> u16 {
    let bits = val.to_bits();
    let sign = ((bits >> 16) & 0x8000) as u16;
    let exp = ((bits >> 23) & 0xff).cast_signed();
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
        assert_eq!(hdr.lod_bias, 0.0);
        assert_eq!(hdr.rgba16f[0], f32_to_f16(1.0));
        assert_eq!(hdr.rgba16f[4], 0);
    }

    #[test]
    fn downsamples_power_of_two_with_exact_lod_bias() {
        let mut data = b"#?RADIANCE\nFORMAT=32-bit_rle_rgbe\n\n-Y 2 +X 4\n".to_vec();
        // 4x2 image: left 2x2 is 1.0, right 2x2 is 0.0
        for _ in 0..2 {
            data.extend_from_slice(&[128, 128, 128, 129]);
            data.extend_from_slice(&[128, 128, 128, 129]);
            data.extend_from_slice(&[0, 0, 0, 0]);
            data.extend_from_slice(&[0, 0, 0, 0]);
        }
        let hdr = HdriImage::from_rgbe_bytes_max_width(&data, 2).unwrap();
        assert_eq!((hdr.width, hdr.height), (2, 1));
        assert!((hdr.lod_bias - 1.0).abs() < 1e-6);
        assert_eq!(hdr.rgba16f[0], f32_to_f16(1.0));
        assert_eq!(hdr.rgba16f[4], 0);
    }
}
