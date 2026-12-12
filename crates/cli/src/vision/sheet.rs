use super::{Scene, plan::Sample};
use crate::{CliError, build_contact_sheet, ensure_parent_dir, inspect};
use image::{ImageFormat, Rgba, RgbaImage, imageops};
use std::{fmt::Write as _, fs, path::Path};
use understudy_build_chrome::rasterize_svg;
use understudy_build_lens::{Finish, GpuContext, StageEngine, Tone};
use understudy_build_qc::ContactSheetOptions;
use understudy_build_stage::{MediaKind, classify_media_path, list_sequence_frames};

const CAPTION: u32 = 42;
pub(super) struct Output<'a> {
    pub(super) path: &'a Path,
    pub(super) label: Option<&'a str>,
    pub(super) samples: &'a [Sample],
}

fn captions(out: &Output<'_>, width: u32) -> Result<RgbaImage, CliError> {
    let samples = out.samples;
    let prefix = out.label.map_or_else(String::new, |name| {
        let short: String = name
            .chars()
            .filter(|c| !c.is_control())
            .take(if width >= 450 { 16 } else { 9 })
            .collect();
        format!(
            "{} · ",
            short
                .replace('&', "&amp;")
                .replace('<', "&lt;")
                .replace('>', "&gt;")
        )
    });
    let height = samples.len() as u32 * CAPTION;
    let mut svg = format!(
        r##"<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}"><rect width="100%" height="100%" fill="#1b1d22"/>"##
    );
    for (i, s) in samples.iter().enumerate() {
        let center = i as u32 * CAPTION + 26;
        let x = width - 12;
        let color = if s.problem { "#ff9b80" } else { "#becbff" };
        let label = s.labels[0];
        let frame = s.frame;
        let seconds = s.seconds;
        write!(svg,r##"<g font-family="Helvetica Neue,Arial,DejaVu Sans,sans-serif" font-size="15" font-weight="600"><text x="12" y="{center}" fill="{color}">{prefix}{label}</text><text x="{x}" text-anchor="end" y="{center}" fill="#f3f5ff">#{frame}  ·  {seconds:.3}s</text></g>"##)
            .map_err(|e|CliError::Usage(e.to_string()))?;
    }
    svg.push_str("</svg>");
    Ok(rasterize_svg(&svg, width, height)?)
}

fn protect(scene: &Scene, out: &Output<'_>) -> Result<(), CliError> {
    if !out
        .path
        .extension()
        .is_some_and(|s| s.eq_ignore_ascii_case("png"))
    {
        return Err(CliError::Usage("review --out must be a PNG".into()));
    }
    let base = scene.path.parent().unwrap_or_else(|| Path::new("."));
    let mut inputs = inspect::dependencies(&scene.stage, base);
    inputs.push(scene.path.clone());
    inputs.extend(scene.motion_path.iter().cloned());
    inputs.extend(scene.stage.audio.iter().map(|a| base.join(&a.src)));
    let output = out.path.canonicalize().ok();
    let dir = std::path::absolute(out.path)?
        .parent()
        .and_then(|d| d.canonicalize().ok());
    if inputs.iter().any(|p| {
        p.canonicalize()
            .is_ok_and(|src| Some(&src) == output.as_ref() || Some(&src) == dir.as_ref())
            || (output.is_some()
                && classify_media_path(p) == MediaKind::Sequence
                && list_sequence_frames(p)
                    .is_ok_and(|files| files.iter().any(|file| file.canonicalize().ok() == output)))
    }) {
        return Err(CliError::Usage("review cannot replace an input".into()));
    }
    Ok(())
}

pub(super) fn save(scene: &Scene, out: &Output<'_>) -> Result<(), CliError> {
    protect(scene, out)?;
    let stage = &scene.stage;
    let finish = Finish {
        grain_strength: 0.01,
        halation: 0.0,
        vignette: 0.05,
        tone: Tone::Neutral,
    };
    let mut engine = StageEngine::new(GpuContext::new()?, stage, &scene.assets, finish)?;
    let frames: Vec<_> = out.samples.iter().map(|s| s.frame).collect();
    let mut media = scene
        .assets
        .open_review_streams(stage.fps as f32, &frames)?;
    let scale = (480. / f64::from(stage.width)).min(608. / f64::from(stage.height));
    let w = (f64::from(stage.width) * scale).round().max(1.) as u32;
    let h = (f64::from(stage.height) * scale).round().max(1.) as u32;
    let width = w.max(360);
    let labels = captions(out, width)?;
    let mut tiles = Vec::new();
    for (i, s) in out.samples.iter().enumerate() {
        let frame = scene.frame(s.frame);
        media.for_each_update::<CliError, _>(frame.time, |slot, bytes| {
            Ok(engine.update_image_rgba(slot, bytes)?)
        })?;
        let image = engine.render_image(&frame)?;
        let thumb = if scale < 1. {
            imageops::thumbnail(&image, w, h)
        } else {
            imageops::resize(&image, w, h, imageops::FilterType::Triangle)
        };
        let mut tile = RgbaImage::from_pixel(width, h + CAPTION, Rgba([15, 16, 19, 255]));
        imageops::replace(&mut tile, &thumb, i64::from((width - w) / 2), 0);
        let strip = imageops::crop_imm(&labels, 0, i as u32 * CAPTION, width, CAPTION).to_image();
        imageops::replace(&mut tile, &strip, 0, i64::from(h));
        tiles.push(tile);
    }
    let cols = (tiles.len() as f32).sqrt().ceil() as u32;
    let sheet = build_contact_sheet(
        &tiles,
        ContactSheetOptions {
            cols,
            tile_width: width,
            gap_px: 7,
        },
    )?;
    ensure_parent_dir(out.path)?;
    let tmp = out
        .path
        .with_extension(format!("{}.tmp", std::process::id()));
    let mut file = fs::File::create_new(&tmp)?;
    let result = sheet.write_to(&mut file, ImageFormat::Png);
    drop(file);
    if let Err(e) = result
        .map_err(CliError::from)
        .and_then(|()| Ok(fs::rename(&tmp, out.path)?))
    {
        drop(fs::remove_file(tmp));
        return Err(e);
    }
    Ok(())
}
