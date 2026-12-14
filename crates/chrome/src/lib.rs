//! Page capture slice stitching, synthetic OS/browser chrome, and 2D device frame compositing.

use std::fs;
use std::path::{Path, PathBuf};

use image::{GenericImage as _, GenericImageView as _, RgbaImage};
use resvg::tiny_skia::{Pixmap, Transform};
use resvg::usvg;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use understudy_build_device::{DeviceSpec, FrameSvgOptions};

#[derive(Debug, Error)]
pub enum ChromeError {
    #[error("failed to read {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("invalid slices manifest: {0}")]
    Manifest(#[from] serde_json::Error),
    #[error("image error: {0}")]
    Image(#[from] image::ImageError),
    #[error("svg parse error: {0}")]
    Svg(#[from] usvg::Error),
    #[error("slices manifest contains no slices")]
    EmptySlices,
    #[error("failed to allocate pixmap {width}x{height}")]
    PixmapAlloc { width: u32, height: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ChromeTheme {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum MediaFit {
    #[default]
    Cover,
    Contain,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlicesManifest {
    pub view_w: u32,
    pub view_h: u32,
    pub scale: u32,
    pub total_h: u32,
    pub slices: Vec<SliceEntry>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SliceEntry {
    pub file: String,
    pub requested_y: u32,
    pub crop_top: u32,
    pub slice_h: u32,
}

/// Stitches 2x viewport slices from a `slices.json` manifest into one full-page RGBA image.
///
/// # Errors
///
/// Returns [`ChromeError`] if the manifest cannot be read or parsed, contains no slices, or any
/// slice image fails to open or composite.
pub fn stitch_slices(manifest_path: &Path) -> Result<RgbaImage, ChromeError> {
    let raw = fs::read_to_string(manifest_path).map_err(|source| ChromeError::Io {
        path: manifest_path.to_path_buf(),
        source,
    })?;
    let manifest: SlicesManifest = serde_json::from_str(&raw)?;
    if manifest.slices.is_empty() {
        return Err(ChromeError::EmptySlices);
    }

    let scale = manifest.scale.max(1);
    let out_w = manifest.view_w * scale;
    let out_h = manifest.total_h * scale;
    let mut canvas = RgbaImage::new(out_w, out_h);
    let base_dir = manifest_path.parent().unwrap_or_else(|| Path::new("."));

    for slice in &manifest.slices {
        let slice_path = {
            let p = Path::new(&slice.file);
            if p.is_absolute() {
                p.to_path_buf()
            } else {
                base_dir.join(p)
            }
        };
        let img = image::open(&slice_path)?.to_rgba8();
        let src_y = slice.crop_top * scale;
        let dst_y = slice.requested_y * scale;
        let copy_h = (slice.slice_h * scale)
            .min(img.height().saturating_sub(src_y))
            .min(out_h.saturating_sub(dst_y));
        let copy_w = img.width().min(out_w);
        if copy_w == 0 || copy_h == 0 {
            continue;
        }
        let cropped = img.view(0, src_y, copy_w, copy_h).to_image();
        canvas.copy_from(&cropped, 0, dst_y)?;
    }

    Ok(canvas)
}

#[derive(Debug, Clone)]
pub struct BrowserChromeSpec {
    pub domain: String,
    pub theme: ChromeTheme,
    pub time_label: String,
    pub width_px: u32,
    pub height_px: u32,
    pub draw_notch: bool,
}

impl Default for BrowserChromeSpec {
    fn default() -> Self {
        Self {
            domain: "understudy.build".to_owned(),
            theme: ChromeTheme::Dark,
            time_label: "Sun Dec 6   15:36".to_owned(),
            width_px: 3024,
            height_px: 178,
            draw_notch: true,
        }
    }
}

/// Renders a synthetic macOS menu bar + Safari toolbar at 2x panel resolution via SVG + system fonts.
///
/// # Errors
///
/// Returns [`ChromeError`] if SVG parsing or rasterization fails.
pub fn render_browser_chrome(spec: &BrowserChromeSpec) -> Result<RgbaImage, ChromeError> {
    let svg = build_chrome_svg(spec);
    rasterize_svg(&svg, spec.width_px, spec.height_px)
}

fn build_chrome_svg(spec: &BrowserChromeSpec) -> String {
    let (menu_bg, bar_bg, border, ink, ink_soft, pill_bg, pill_stroke) = match spec.theme {
        ChromeTheme::Dark => (
            "#141416",
            "#1a1a1c",
            "rgba(255,255,255,0.08)",
            "#f2f2f5",
            "#b8b8be",
            "rgba(255,255,255,0.05)",
            "rgba(255,255,255,0.08)",
        ),
        ChromeTheme::Light => (
            "#e9e9ec",
            "#f5f5f7",
            "rgba(0,0,0,0.09)",
            "#1d1d1f",
            "#5a5a60",
            "rgba(0,0,0,0.045)",
            "rgba(0,0,0,0.08)",
        ),
    };

    let notch = if spec.draw_notch {
        r##"<path d="M 1316 0 H 1708 V 44 A 20 20 0 0 1 1688 64 H 1336 A 20 20 0 0 1 1316 44 Z" fill="#030304"/>
           <circle cx="1512" cy="32" r="7" fill="#101420"/>"##
    } else {
        ""
    };

    let domain = xml_escape(&spec.domain);
    let time_label = xml_escape(&spec.time_label);

    format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 3024 178" width="3024" height="178">
  <rect x="0" y="0" width="3024" height="74" fill="{menu_bg}"/>
  <g transform="translate(38 19) scale(1.12)" fill="{ink}">
    <path d="M14.94 12.6c-.03-2.55 2.08-3.78 2.18-3.84-1.19-1.74-3.04-1.97-3.69-2-1.56-.16-3.06.92-3.85.92-.8 0-2.02-.9-3.33-.87-1.71.03-3.29 1-4.17 2.53-1.79 3.1-.46 7.69 1.28 10.2.85 1.23 1.86 2.61 3.19 2.56 1.28-.05 1.77-.83 3.32-.83 1.54 0 1.98.83 3.33.8 1.38-.03 2.25-1.25 3.09-2.49.98-1.42 1.38-2.81 1.4-2.88-.03-.01-2.69-1.03-2.75-4.1zM12.42 5.1c.71-.86 1.19-2.05 1.06-3.24-1.02.04-2.26.68-2.99 1.54-.65.75-1.22 1.96-1.07 3.12 1.14.09 2.3-.58 3-1.42z"/>
  </g>
  <g font-family="SF Pro Text, Helvetica Neue, Arial, sans-serif" font-size="26" fill="{ink}">
    <text x="92" y="47" font-weight="600">Safari</text>
    <text x="204" y="47" fill="{ink_soft}">File</text>
    <text x="282" y="47" fill="{ink_soft}">Edit</text>
    <text x="364" y="47" fill="{ink_soft}">View</text>
    <text x="458" y="47" fill="{ink_soft}">History</text>
    <text x="582" y="47" fill="{ink_soft}">Bookmarks</text>
    <text x="748" y="47" fill="{ink_soft}">Develop</text>
    <text x="884" y="47" fill="{ink_soft}">Window</text>
    <text x="1016" y="47" fill="{ink_soft}">Help</text>
  </g>
  <g stroke="{ink}" fill="none" stroke-width="2.6" stroke-linecap="round">
    <rect x="2520" y="27" width="44" height="22" rx="5"/>
    <rect x="2524" y="31" width="31" height="14" rx="2" fill="{ink}" stroke="none"/>
    <rect x="2566" y="33" width="3.5" height="10" rx="1" fill="{ink}" stroke="none"/>
    <path d="M 2600 36 A 18 18 0 0 1 2628 36"/>
    <path d="M 2605 41 A 12 12 0 0 1 2623 41"/>
    <circle cx="2614" cy="47" r="2.2" fill="{ink}" stroke="none"/>
    <circle cx="2662" cy="36" r="9"/>
    <line x1="2669" y1="43" x2="2676" y2="50"/>
    <rect x="2704" y="26" width="26" height="10" rx="5"/>
    <rect x="2704" y="40" width="26" height="10" rx="5"/>
  </g>
  <text x="2762" y="47" font-family="SF Pro Text, Helvetica Neue, Arial, sans-serif" font-size="26" font-weight="500" fill="{ink}">{time_label}</text>
  {notch}
  <rect x="0" y="74" width="3024" height="104" fill="{bar_bg}"/>
  <rect x="0" y="176" width="3024" height="2" fill="{border}"/>
  <circle cx="46" cy="126" r="12" fill="#ff5f57"/>
  <circle cx="86" cy="126" r="12" fill="#febc2e"/>
  <circle cx="126" cy="126" r="12" fill="#28c840"/>
  <g stroke="{ink_soft}" fill="none" stroke-width="3" stroke-linecap="round" stroke-linejoin="round" opacity="0.6">
    <polyline points="234,114 222,126 234,138"/>
    <polyline points="282,114 294,126 282,138"/>
  </g>
  <rect x="1080" y="96" width="864" height="60" rx="14" fill="{pill_bg}" stroke="{pill_stroke}" stroke-width="1.5"/>
  <g fill="{ink_soft}" stroke="{ink_soft}" stroke-width="2.2">
    <rect x="1408" y="123" width="14" height="11" rx="2.5" stroke="none"/>
    <path d="M 1410.5 123 V 119 A 4.5 4.5 0 0 1 1419.5 119 V 123" fill="none"/>
  </g>
  <text x="1436" y="135" font-family="SF Pro Text, Helvetica Neue, Arial, sans-serif" font-size="26" fill="{ink}">{domain}</text>
  <path d="M 1922 121 A 9 9 0 1 1 1910 118" fill="none" stroke="{ink_soft}" stroke-width="2.4" stroke-linecap="round"/>
  <g stroke="{ink_soft}" stroke-width="3" stroke-linecap="round">
    <line x1="2960" y1="114" x2="2960" y2="138"/>
    <line x1="2948" y1="126" x2="2972" y2="126"/>
  </g>
</svg>"##
    )
}

#[derive(Debug, Clone)]
pub struct DeviceFrameOptions {
    pub scale: f32,
    pub padding_pt: f32,
    pub transparent_bg: bool,
    pub background: String,
    pub fit: MediaFit,
}

impl Default for DeviceFrameOptions {
    fn default() -> Self {
        Self {
            scale: 1.0,
            padding_pt: 24.0,
            transparent_bg: true,
            background: "#f4f4f5".to_owned(),
            fit: MediaFit::Cover,
        }
    }
}

/// Renders a deterministic 2D device frame PNG (`device-frames`) and composites optional screen media
/// without stretching.
///
/// # Errors
///
/// Returns [`ChromeError`] if frame SVG rasterization or image compositing fails.
pub fn render_device_frame(
    spec: &DeviceSpec,
    content: Option<&RgbaImage>,
    options: &DeviceFrameOptions,
) -> Result<RgbaImage, ChromeError> {
    let scale = options.scale.max(0.25);
    let svg_opts = FrameSvgOptions {
        screen_fill: "#131313".to_owned(),
        padding_pt: options.padding_pt,
        transparent_bg: options.transparent_bg,
        background: options.background.clone(),
        cutout_only: false,
    };
    let bounds = spec.bounds_pt();
    let out_w = ((bounds.case_width + options.padding_pt * 2.0) * scale).round() as u32;
    let out_h = ((bounds.case_height + options.padding_pt * 2.0) * scale).round() as u32;

    let mut base = rasterize_svg(&spec.to_svg(&svg_opts), out_w, out_h)?;

    if let Some(media) = content {
        let sx = ((options.padding_pt + bounds.screen_x) * scale).round() as u32;
        let sy = ((options.padding_pt + bounds.screen_y) * scale).round() as u32;
        let sw = (bounds.screen_width * scale).round().max(1.0) as u32;
        let sh = (bounds.screen_height * scale).round().max(1.0) as u32;

        let fitted = fit_media(media, (sw, sh), options.fit);
        let copy_w = fitted.width().min(out_w.saturating_sub(sx));
        let copy_h = fitted.height().min(out_h.saturating_sub(sy));
        if copy_w > 0 && copy_h > 0 {
            let view = fitted.view(0, 0, copy_w, copy_h).to_image();
            base.copy_from(&view, sx, sy)?;
        }

        // Re-overlay only the cutout so notches/Dynamic Islands sit above screen content
        let cutout_only = spec.to_svg(&FrameSvgOptions {
            screen_fill: "none".to_owned(),
            padding_pt: options.padding_pt,
            transparent_bg: true,
            background: String::new(),
            cutout_only: true,
        });
        let overlay = rasterize_svg(&cutout_only, out_w, out_h)?;
        // Copy only cutout pixels inside the screen rectangle (very dark hardware pixels over screen)
        for y in sy..(sy + copy_h) {
            for x in sx..(sx + copy_w) {
                let p = overlay.get_pixel(x, y);
                if p[3] > 0 {
                    let dst = base.get_pixel_mut(x, y);
                    let a = f32::from(p[3]) / 255.0;
                    for c in 0..3 {
                        dst[c] =
                            (f32::from(p[c]) * a + f32::from(dst[c]) * (1.0 - a)).round() as u8;
                    }
                }
            }
        }
    }

    Ok(base)
}

fn fit_media(src: &RgbaImage, target: (u32, u32), fit: MediaFit) -> RgbaImage {
    let (tw, th) = target;
    let sw = src.width().max(1) as f32;
    let sh = src.height().max(1) as f32;
    let scale = match fit {
        MediaFit::Cover => (tw as f32 / sw).max(th as f32 / sh),
        MediaFit::Contain => (tw as f32 / sw).min(th as f32 / sh),
    };
    let rw = (sw * scale).round().max(1.0) as u32;
    let rh = (sh * scale).round().max(1.0) as u32;
    let resized = image::imageops::resize(src, rw, rh, image::imageops::FilterType::CatmullRom);
    let mut out = RgbaImage::from_pixel(tw, th, image::Rgba([19, 19, 19, 255]));
    match fit {
        MediaFit::Cover => {
            // Crop from top-center so hero headers stay intact
            let crop_x = rw.saturating_sub(tw) / 2;
            let view = resized.view(crop_x, 0, tw.min(rw), th.min(rh)).to_image();
            image::imageops::replace(&mut out, &view, 0, 0);
        }
        MediaFit::Contain => {
            let ox = tw.saturating_sub(rw) / 2;
            let oy = th.saturating_sub(rh) / 2;
            image::imageops::replace(&mut out, &resized, i64::from(ox), i64::from(oy));
        }
    }
    out
}

fn shared_system_fonts() -> std::sync::Arc<usvg::fontdb::Database> {
    static FONTS: std::sync::OnceLock<std::sync::Arc<usvg::fontdb::Database>> =
        std::sync::OnceLock::new();
    std::sync::Arc::clone(FONTS.get_or_init(|| {
        let mut db = usvg::fontdb::Database::new();
        db.load_system_fonts();
        std::sync::Arc::new(db)
    }))
}

/// Rasterizes an SVG document into an un-premultiplied `RgbaImage` of size `width` x `height`.
///
/// # Errors
///
/// Returns [`ChromeError::Svg`] if `svg` fails to parse or [`ChromeError::PixmapAlloc`] if the
/// requested dimensions cannot be allocated.
pub fn rasterize_svg(svg: &str, width: u32, height: u32) -> Result<RgbaImage, ChromeError> {
    let opt = usvg::Options {
        fontdb: shared_system_fonts(),
        ..usvg::Options::default()
    };
    let tree = usvg::Tree::from_str(svg, &opt)?;
    let mut pixmap =
        Pixmap::new(width, height).ok_or(ChromeError::PixmapAlloc { width, height })?;
    let sx = width as f32 / tree.size().width();
    let sy = height as f32 / tree.size().height();
    resvg::render(&tree, Transform::from_scale(sx, sy), &mut pixmap.as_mut());

    // tiny-skia outputs premultiplied RGBA; un-premultiply for standard RgbaImage
    let mut rgba = pixmap.take();
    for px in rgba.as_chunks_mut::<4>().0 {
        let a = px[3];
        if a > 0 && a < 255 {
            let af = f32::from(a) / 255.0;
            px[0] = ((f32::from(px[0]) / af).min(255.0)) as u8;
            px[1] = ((f32::from(px[1]) / af).min(255.0)) as u8;
            px[2] = ((f32::from(px[2]) / af).min(255.0)) as u8;
        }
    }
    RgbaImage::from_raw(width, height, rgba).ok_or(ChromeError::PixmapAlloc { width, height })
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;
    use understudy_build_device::DeviceId;

    #[test]
    fn renders_dark_and_light_browser_chrome_at_exact_dimensions() {
        let dark = render_browser_chrome(&BrowserChromeSpec {
            width_px: 1512,
            height_px: 89,
            theme: ChromeTheme::Dark,
            ..Default::default()
        })
        .expect("dark chrome");
        assert_eq!(dark.dimensions(), (1512, 89));

        let light = render_browser_chrome(&BrowserChromeSpec {
            width_px: 1512,
            height_px: 89,
            theme: ChromeTheme::Light,
            ..Default::default()
        })
        .expect("light chrome");
        assert_eq!(light.dimensions(), (1512, 89));
        // Dark chrome background must be darker than light chrome background
        assert!(dark.get_pixel(10, 80)[0] < light.get_pixel(10, 80)[0]);
    }

    #[test]
    fn renders_transparent_device_frame_with_zero_alpha_outside_hardware() {
        let spec = DeviceId::Iphone18Pro.spec();
        let img = render_device_frame(
            &spec,
            None,
            &DeviceFrameOptions {
                scale: 0.5,
                padding_pt: 20.0,
                transparent_bg: true,
                ..Default::default()
            },
        )
        .expect("frame");
        // Corner pixel outside hardware must have alpha == 0
        assert_eq!(img.get_pixel(0, 0)[3], 0);
        // Center screen pixel must be opaque
        assert_eq!(img.get_pixel(img.width() / 2, img.height() / 2)[3], 255);
    }

    #[test]
    fn composites_media_visible_inside_device_frame_under_cutout() {
        let spec = DeviceId::MacbookPro14.spec();
        let bright = RgbaImage::from_pixel(400, 260, image::Rgba([220, 180, 120, 255]));
        let img = render_device_frame(
            &spec,
            Some(&bright),
            &DeviceFrameOptions {
                scale: 0.4,
                padding_pt: 16.0,
                transparent_bg: true,
                ..Default::default()
            },
        )
        .expect("framed media");
        let center = img.get_pixel(img.width() / 2, img.height() / 2);
        assert!(
            center[0] > 200 && center[1] > 160,
            "media must remain visible at screen center, got {center:?}"
        );
    }

    #[test]
    fn stitches_overlapping_slices_cleanly() {
        let dir =
            std::env::temp_dir().join(format!("understudy-chrome-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let s0 = RgbaImage::from_pixel(40, 20, image::Rgba([10, 20, 30, 255]));
        let mut s1 = RgbaImage::from_pixel(40, 20, image::Rgba([200, 100, 50, 255]));
        // Top 10px of s1 is overlap that must be cropped away
        for y in 0..10 {
            for x in 0..40 {
                s1.put_pixel(x, y, image::Rgba([255, 0, 0, 255]));
            }
        }
        s0.save(dir.join("s0.png")).unwrap();
        s1.save(dir.join("s1.png")).unwrap();
        let manifest = r#"{
          "viewW": 20, "viewH": 10, "scale": 2, "totalH": 15,
          "slices": [
            {"file": "s0.png", "requestedY": 0, "cropTop": 0, "sliceH": 10},
            {"file": "s1.png", "requestedY": 10, "cropTop": 5, "sliceH": 5}
          ]
        }"#;
        let mp = dir.join("slices.json");
        fs::write(&mp, manifest).unwrap();
        let stitched = stitch_slices(&mp).unwrap();
        assert_eq!(stitched.dimensions(), (40, 30));
        assert_eq!(stitched.get_pixel(5, 5), &image::Rgba([10, 20, 30, 255]));
        assert_eq!(stitched.get_pixel(5, 25), &image::Rgba([200, 100, 50, 255]));
        drop(fs::remove_dir_all(&dir));
    }
}
