use super::{Scene, plan::Sample};
use crate::{CliError, build_contact_sheet, ensure_parent_dir, inspect, save_png_fast};
use image::{Rgba, RgbaImage, imageops};
use std::{fmt::Write as _, fs, path::Path};
use understudy_build_chrome::rasterize_svg;
use understudy_build_lens::{Finish, StageEngine, Tone};
use understudy_build_qc::ContactSheetOptions;
use understudy_build_stage::{Assets, MediaKind, Stage, classify_media_path, list_sequence_frames};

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

pub(super) const REVIEW_FINISH: Finish = Finish {
    grain_strength: 0.01,
    halation: 0.0,
    vignette: 0.05,
    tone: Tone::Neutral,
};

pub(super) fn review_render_scale(stage: &Stage) -> f32 {
    let scale = (480. / f64::from(stage.width)).min(608. / f64::from(stage.height));
    let w = (f64::from(stage.width) * scale).round();
    let h = (f64::from(stage.height) * scale).round();
    if scale < 1.0 && w >= 64.0 && h >= 64.0 {
        scale as f32
    } else {
        1.0
    }
}

pub(super) fn save_with_engine(
    scene: &Scene,
    out: &Output<'_>,
    render_stage: &Stage,
    render_assets: &Assets,
    engine: &mut StageEngine,
) -> Result<(), CliError> {
    static TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    protect(scene, out)?;
    let stage = &scene.stage;
    let frames: Vec<_> = out.samples.iter().map(|s| s.frame).collect();
    let mut media = render_assets.open_review_streams(render_stage.fps as f32, &frames)?;
    let scale = (480. / f64::from(stage.width)).min(608. / f64::from(stage.height));
    let w = (f64::from(stage.width) * scale).round().max(1.) as u32;
    let h = (f64::from(stage.height) * scale).round().max(1.) as u32;
    let width = w.max(360);
    let (rendered, labels) = std::thread::scope(|scope| {
        let cap_handle = scope.spawn(|| captions(out, width));
        let mut rendered = Vec::with_capacity(out.samples.len());
        for s in out.samples {
            let ov = scene.motion.as_ref().and_then(|m| m.for_frame(s.frame));
            let frame = render_stage.frame_with_override(s.frame, render_assets, ov);
            media.for_each_update::<CliError, _>(frame.time, |slot, bytes| {
                Ok(engine.update_image_rgba(slot, bytes)?)
            })?;
            rendered.push(engine.render_image(&frame)?);
        }
        let labels = cap_handle.join().map_err(|panic| {
            CliError::Usage(format!("caption rasterizer panicked: {panic:?}"))
        })??;
        Ok::<_, CliError>((rendered, labels))
    })?;
    let tiles: Vec<RgbaImage> =
        if rendered.len() <= 1 {
            rendered
                .iter()
                .enumerate()
                .map(|(i, image)| compose_tile(image, &labels, i as u32, w, h, width, scale))
                .collect()
        } else {
            std::thread::scope(|scope| {
                let labels_ref = &labels;
                let mut handles = Vec::with_capacity(rendered.len());
                for (i, image) in rendered.iter().enumerate() {
                    handles.push(scope.spawn(move || {
                        compose_tile(image, labels_ref, i as u32, w, h, width, scale)
                    }));
                }
                handles
                    .into_iter()
                    .map(|handle| {
                        handle.join().map_err(|panic| {
                            CliError::Usage(format!("tile worker panicked: {panic:?}"))
                        })
                    })
                    .collect::<Result<Vec<_>, _>>()
            })?
        };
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
    let seq = TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    let tmp = out
        .path
        .with_extension(format!("{}.{seq}.tmp", std::process::id()));
    let result = save_png_fast(&sheet, &tmp).and_then(|()| Ok(fs::rename(&tmp, out.path)?));
    if let Err(e) = result {
        drop(fs::remove_file(tmp));
        return Err(e);
    }
    Ok(())
}

fn compose_tile(
    image: &RgbaImage,
    labels: &RgbaImage,
    index: u32,
    w: u32,
    h: u32,
    width: u32,
    scale: f64,
) -> RgbaImage {
    let mut tile = RgbaImage::from_pixel(width, h + CAPTION, Rgba([15, 16, 19, 255]));
    if image.dimensions() == (w, h) {
        imageops::replace(&mut tile, image, i64::from((width - w) / 2), 0);
    } else {
        let thumb = if scale < 1. {
            imageops::thumbnail(image, w, h)
        } else {
            imageops::resize(image, w, h, imageops::FilterType::Triangle)
        };
        imageops::replace(&mut tile, &thumb, i64::from((width - w) / 2), 0);
    }
    let strip = imageops::crop_imm(labels, 0, index * CAPTION, width, CAPTION).to_image();
    imageops::replace(&mut tile, &strip, 0, i64::from(h));
    tile
}
