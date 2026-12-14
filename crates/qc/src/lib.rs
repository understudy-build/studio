//! Automated screen-fill, legibility, cut-blink, and contact-sheet verification for software films
//! and photos.

use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use image::{GenericImage as _, RgbaImage};
use serde::{Deserialize, Serialize};
use thiserror::Error;
use understudy_build_optics::ThemeMode;

#[derive(Debug, Error)]
pub enum QcError {
    #[error("no frames provided for contact sheet")]
    EmptyFrames,
    #[error("external tool '{tool}' failed: {message}")]
    ToolFailed { tool: &'static str, message: String },
    #[error("io error at {path}: {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("json parse error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("image error: {0}")]
    Image(#[from] image::ImageError),
}

#[derive(Debug, Clone, Serialize)]
pub struct ScreenFillReport {
    pub passed: bool,
    pub border_fraction: f32,
    pub mean_border_luma: f32,
    pub mean_inner_luma: f32,
    pub bright_corner_ratio: f32,
    pub note: String,
}

/// Checks whether the outer `border_fraction` (default 0.02 = 2%) of a frame looks like screen content
/// rather than a bright room corner or dead black bezel leak.
#[must_use]
pub fn check_screen_fill(img: &RgbaImage, border_fraction: f32) -> ScreenFillReport {
    let w = img.width();
    let h = img.height();
    let bx = ((w as f32 * border_fraction).round() as u32).max(2);
    let by = ((h as f32 * border_fraction).round() as u32).max(2);

    let mut border_sum = 0.0_f64;
    let mut border_n = 0_u64;
    let mut inner_sum = 0.0_f64;
    let mut inner_n = 0_u64;
    let mut corner_outliers = 0_u64;
    let mut corner_n = 0_u64;

    for y in (0..h).step_by(2) {
        for x in (0..w).step_by(2) {
            let p = img.get_pixel(x, y);
            let luma =
                0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2]);
            let on_border = x < bx || x >= w - bx || y < by || y >= h - by;
            if on_border {
                border_sum += luma;
                border_n += 1;
            } else {
                inner_sum += luma;
                inner_n += 1;
            }
        }
    }

    let mean_border = (border_sum / border_n.max(1) as f64) as f32;
    let mean_inner = (inner_sum / inner_n.max(1) as f64) as f32;

    // Inspect the 4 small 3% corner patches for sudden bright backdrop leaks on dark UIs
    let cw = ((w as f32 * 0.03).round() as u32).max(4);
    let ch = ((h as f32 * 0.03).round() as u32).max(4);
    let corners = [(0, 0), (w - cw, 0), (0, h - ch), (w - cw, h - ch)];
    for &(cx, cy) in &corners {
        for y in cy..(cy + ch) {
            for x in cx..(cx + cw) {
                let p = img.get_pixel(x, y);
                let luma =
                    0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2]);
                if (luma - mean_inner).abs() > 110.0 && luma > 160.0 {
                    corner_outliers += 1;
                }
                corner_n += 1;
            }
        }
    }
    let bright_corner_ratio = corner_outliers as f32 / corner_n.max(1) as f32;
    let passed = bright_corner_ratio < 0.08;
    let note = if passed {
        "outer 2% border consistent with screen content".to_owned()
    } else {
        format!(
            "possible backdrop leak in frame corners ({:.1}% bright outlier pixels)",
            bright_corner_ratio * 100.0
        )
    };
    ScreenFillReport {
        passed,
        border_fraction,
        mean_border_luma: mean_border,
        mean_inner_luma: mean_inner,
        bright_corner_ratio,
        note,
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct LegibilityReport {
    pub passed: bool,
    pub p02_luma: u8,
    pub p50_luma: u8,
    pub p98_luma: u8,
    pub contrast_span: u8,
    pub clipped_white_ratio: f32,
    pub note: String,
}

/// Measures luminance separation and highlight clipping per `photographing-software` §6.
#[must_use]
pub fn check_legibility(img: &RgbaImage, theme: ThemeMode) -> LegibilityReport {
    let mut hist = [0_u64; 256];
    let mut total = 0_u64;
    let mut clipped = 0_u64;
    for y in (0..img.height()).step_by(2) {
        for x in (0..img.width()).step_by(2) {
            let p = img.get_pixel(x, y);
            let luma =
                (0.2126 * f32::from(p[0]) + 0.7152 * f32::from(p[1]) + 0.0722 * f32::from(p[2]))
                    .round()
                    .clamp(0.0, 255.0) as usize;
            hist[luma] += 1;
            if luma >= 253 {
                clipped += 1;
            }
            total += 1;
        }
    }

    let pct = |q: f64| -> u8 {
        let target = (total as f64 * q) as u64;
        let mut acc = 0_u64;
        for (i, &c) in hist.iter().enumerate() {
            acc += c;
            if acc >= target {
                return i as u8;
            }
        }
        255
    };

    let p02 = pct(0.02);
    let p50 = pct(0.50);
    let p98 = pct(0.98);
    let contrast_span = p98.saturating_sub(p02);
    let clipped_white_ratio = clipped as f32 / total.max(1) as f32;

    let passed = match theme {
        ThemeMode::Dark => contrast_span >= 40 && clipped_white_ratio < 0.02,
        ThemeMode::Light => contrast_span >= 40 && p02 <= 60 && clipped_white_ratio < 0.05,
    };
    let note = if passed {
        format!("contrast span {contrast_span}, p02={p02}, p98={p98}")
    } else {
        format!(
            "legibility warning: span={contrast_span}, p02={p02}, p98={p98}, clipped={:.2}%",
            clipped_white_ratio * 100.0
        )
    };
    LegibilityReport {
        passed,
        p02_luma: p02,
        p50_luma: p50,
        p98_luma: p98,
        contrast_span,
        clipped_white_ratio,
        note,
    }
}

#[derive(Debug, Clone, Copy)]
pub struct ContactSheetOptions {
    pub cols: u32,
    pub tile_width: u32,
    pub gap_px: u32,
}

impl Default for ContactSheetOptions {
    fn default() -> Self {
        Self {
            cols: 2,
            tile_width: 640,
            gap_px: 4,
        }
    }
}

const CONTACT_SHEET_BG: image::Rgba<u8> = image::Rgba([10, 10, 12, 255]);

/// Computes `(dx, dy, fit_w, fit_h)` to place `src` inside `cell` (`tile_w x tile_h`) with
/// aspect-ratio-preserving `contain` centering. Frames matching `first`'s exact aspect ratio fill
/// the cell so uniform-aspect contact sheets stay pixel-identical.
fn fit_tile_rect(src: (u32, u32), first: (u32, u32), cell: (u32, u32)) -> (u32, u32, u32, u32) {
    let (src_w, src_h) = src;
    let (first_w, first_h) = first;
    let (tile_w, tile_h) = cell;

    if u64::from(src_w) * u64::from(first_h) == u64::from(src_h) * u64::from(first_w) {
        return (0, 0, tile_w, tile_h);
    }

    let (fit_w, fit_h) =
        if u64::from(src_w) * u64::from(tile_h) >= u64::from(tile_w) * u64::from(src_h) {
            let h = ((f64::from(src_h) / f64::from(src_w)) * f64::from(tile_w))
                .round()
                .clamp(1.0, f64::from(tile_h)) as u32;
            (tile_w, h)
        } else {
            let w = ((f64::from(src_w) / f64::from(src_h)) * f64::from(tile_h))
                .round()
                .clamp(1.0, f64::from(tile_w)) as u32;
            (w, tile_h)
        };
    let dx = (tile_w - fit_w) / 2;
    let dy = (tile_h - fit_h) / 2;
    (dx, dy, fit_w, fit_h)
}

/// Tiles frames into a single contact-sheet PNG for visual inspection.
///
/// Cell dimensions derive from `frames[0]`'s aspect ratio; frames with different aspect ratios are
/// scaled with `contain` and centered on the `#0a0a0c` canvas without stretching.
///
/// # Errors
///
/// Returns [`QcError::EmptyFrames`] if `frames` is empty or [`QcError::Image`] if compositing
/// fails.
pub fn build_contact_sheet(
    frames: &[RgbaImage],
    options: ContactSheetOptions,
) -> Result<RgbaImage, QcError> {
    if frames.is_empty() {
        return Err(QcError::EmptyFrames);
    }
    let cols = options.cols.max(1);
    let rows = (frames.len() as u32).div_ceil(cols);
    let first = &frames[0];
    let tile_w = options.tile_width.max(64);
    let tile_h = ((first.height() as f32 / first.width().max(1) as f32) * tile_w as f32)
        .round()
        .max(1.0) as u32;
    let gap = options.gap_px;

    let out_w = cols * tile_w + gap * cols.saturating_sub(1);
    let out_h = rows * tile_h + gap * rows.saturating_sub(1);
    let mut sheet = RgbaImage::from_pixel(out_w, out_h, CONTACT_SHEET_BG);
    let first_dims = first.dimensions();

    // Resize tiles in parallel across cores when building multi-frame sheets.
    let tiles: Vec<Option<(u32, u32, Option<RgbaImage>)>> = if frames.len() <= 1 {
        frames
            .iter()
            .enumerate()
            .map(|(i, frame)| prepare_tile(i, frame, first_dims, (cols, tile_w, tile_h, gap)))
            .collect()
    } else {
        std::thread::scope(|s| {
            #[expect(
                clippy::needless_collect,
                reason = "spawn every tile resize worker before joining so tiles scale in parallel"
            )]
            let handles: Vec<_> = frames
                .iter()
                .enumerate()
                .map(|(i, frame)| {
                    s.spawn(move || prepare_tile(i, frame, first_dims, (cols, tile_w, tile_h, gap)))
                })
                .collect();
            handles
                .into_iter()
                .map(|h| h.join().unwrap_or(None))
                .collect()
        })
    };

    for (frame, tile) in frames.iter().zip(tiles) {
        if let Some((px, py, resized)) = tile {
            let src = resized.as_ref().unwrap_or(frame);
            sheet.copy_from(src, px, py)?;
        }
    }

    Ok(sheet)
}

fn prepare_tile(
    index: usize,
    frame: &RgbaImage,
    first_dims: (u32, u32),
    grid: (u32, u32, u32, u32),
) -> Option<(u32, u32, Option<RgbaImage>)> {
    if frame.width() == 0 || frame.height() == 0 {
        return None;
    }
    let (cols, tile_w, tile_h, gap) = grid;
    let col = index as u32 % cols;
    let row = index as u32 / cols;
    let x = col * (tile_w + gap);
    let y = row * (tile_h + gap);
    let (dx, dy, fit_w, fit_h) = fit_tile_rect(frame.dimensions(), first_dims, (tile_w, tile_h));
    let resized = (frame.dimensions() != (fit_w, fit_h)).then(|| {
        image::imageops::resize(frame, fit_w, fit_h, image::imageops::FilterType::Triangle)
    });
    Some((x + dx, y + dy, resized))
}

#[derive(Debug, Clone)]
pub struct VideoQcConfig {
    pub expected_frames: Option<u32>,
    pub expected_fps: Option<u32>,
    pub planned_cuts: Vec<u32>,
    pub max_non_cut_luma_step: f32,
    pub max_stray_diff_yavg: f32,
    pub contact_sheet_out: Option<PathBuf>,
}

impl Default for VideoQcConfig {
    fn default() -> Self {
        Self {
            expected_frames: None,
            expected_fps: None,
            planned_cuts: Vec::new(),
            max_non_cut_luma_step: 3.0,
            max_stray_diff_yavg: 18.0,
            contact_sheet_out: None,
        }
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct CutMeasurement {
    pub frame: u32,
    pub luma_step: f32,
    pub diff_yavg: Option<f32>,
}

#[derive(Debug, Clone, Serialize)]
pub struct VideoQcReport {
    pub passed: bool,
    pub codec: String,
    pub pix_fmt: String,
    pub width: u32,
    pub height: u32,
    pub fps: String,
    pub frames: u32,
    pub duration_sec: f64,
    pub size_bytes: u64,
    pub cuts: Vec<CutMeasurement>,
    pub blinks: Vec<u32>,
    pub max_non_cut_luma_step: f32,
    pub max_non_cut_frame: u32,
    pub stray_jump_frames: Vec<u32>,
    pub failures: Vec<String>,
}

#[derive(Deserialize)]
struct FfprobeOut {
    streams: Vec<FfprobeStream>,
    format: FfprobeFormat,
}

#[derive(Deserialize)]
struct FfprobeStream {
    codec_name: String,
    pix_fmt: String,
    width: u32,
    height: u32,
    r_frame_rate: String,
    nb_frames: Option<String>,
    duration: Option<String>,
}

#[derive(Deserialize)]
struct FfprobeFormat {
    size: Option<String>,
    duration: Option<String>,
}

/// Measures per-frame luma and frame differences in one pass over the encoded MP4.
///
/// # Errors
///
/// Returns [`QcError`] if `ffprobe` or `ffmpeg` fails, JSON/stats output cannot be parsed, or
/// the requested contact sheet cannot be written.
#[expect(
    clippy::too_many_lines,
    reason = "sequential video probe, filter-graph pass, and threshold evaluation"
)]
pub fn verify_video(video_path: &Path, config: &VideoQcConfig) -> Result<VideoQcReport, QcError> {
    let probe_out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=codec_name,pix_fmt,width,height,r_frame_rate,nb_frames,duration",
            "-show_entries",
            "format=size,duration",
            "-of",
            "json",
        ])
        .arg(video_path)
        .output()
        .map_err(|e| QcError::ToolFailed {
            tool: "ffprobe",
            message: e.to_string(),
        })?;
    if !probe_out.status.success() {
        return Err(QcError::ToolFailed {
            tool: "ffprobe",
            message: String::from_utf8_lossy(&probe_out.stderr).into_owned(),
        });
    }
    let parsed: FfprobeOut = serde_json::from_slice(&probe_out.stdout)?;
    let stream = parsed.streams.first().ok_or_else(|| QcError::ToolFailed {
        tool: "ffprobe",
        message: "no video stream found".to_owned(),
    })?;

    let declared_frames = stream
        .nb_frames
        .as_deref()
        .and_then(|s| s.parse::<u32>().ok());
    let sheet = config
        .contact_sheet_out
        .as_deref()
        .zip(declared_frames)
        .map(|(out, frames)| (out, sheet_filter(config, frames)));
    let trace = measure(video_path, sheet)?;
    let frames = declared_frames.unwrap_or(trace.len() as u32);
    let duration_sec = stream
        .duration
        .as_deref()
        .or(parsed.format.duration.as_deref())
        .and_then(|s| s.parse::<f64>().ok())
        .unwrap_or(0.0);
    let size_bytes = parsed
        .format
        .size
        .as_deref()
        .and_then(|s| s.parse::<u64>().ok())
        .unwrap_or(0);

    let mut max_non_cut = 0.0_f32;
    let mut max_non_cut_frame = 0_u32;
    let mut blinks = Vec::new();
    let mut cuts = Vec::new();

    let mut stray_jump_frames = Vec::new();
    let planned: std::collections::BTreeSet<_> = config.planned_cuts.iter().copied().collect();
    for i in 1..trace.len() {
        let step = (trace[i].luma - trace[i - 1].luma).abs();
        let fi = i as u32;
        if planned.contains(&fi) {
            cuts.push(CutMeasurement {
                frame: fi,
                luma_step: step,
                diff_yavg: Some(trace[i].difference),
            });
            if i >= 2
                && (trace[i - 1].luma - trace[i - 2].luma).abs() > config.max_non_cut_luma_step
            {
                blinks.push(fi - 1);
            }
            if i + 1 < trace.len()
                && (trace[i + 1].luma - trace[i].luma).abs() > config.max_non_cut_luma_step
            {
                blinks.push(fi + 1);
            }
        } else if step > max_non_cut {
            max_non_cut = step;
            max_non_cut_frame = fi;
        }
        if trace[i].difference > config.max_stray_diff_yavg
            && planned
                .range(fi - 1..=fi.saturating_add(1))
                .next()
                .is_none()
        {
            stray_jump_frames.push(fi);
        }
    }

    // Some containers have no frame count. Only then do we need a second
    // decode to locate the midpoint of the last shot.
    if declared_frames.is_none()
        && let Some(sheet_out) = &config.contact_sheet_out
    {
        let out = Command::new("ffmpeg")
            .args(["-v", "error", "-nostdin", "-y", "-i"])
            .arg(video_path)
            .args([
                "-vf",
                &sheet_filter(config, frames),
                "-frames:v",
                "1",
                "-fps_mode",
                "passthrough",
            ])
            .arg(sheet_out)
            .output()
            .map_err(|error| ffmpeg_error(&error))?;
        ensure_success(&out)?;
    }

    let mut failures = Vec::new();
    if trace.len() != frames as usize {
        failures.push(format!(
            "video declares {frames} frames, decoded {}",
            trace.len()
        ));
    }
    if let Some(exp) = config.expected_frames
        && frames != exp
    {
        failures.push(format!("expected {exp} frames, found {frames}"));
    }
    if let Some(exp_fps) = config.expected_fps {
        let expected_str = format!("{exp_fps}/1");
        if stream.r_frame_rate != expected_str {
            failures.push(format!(
                "expected fps {expected_str}, found {}",
                stream.r_frame_rate
            ));
        }
    }
    if !blinks.is_empty() {
        failures.push(format!("cut blink detected near frames {blinks:?}"));
    }
    if max_non_cut > config.max_non_cut_luma_step {
        failures.push(format!(
            "non-cut luma step {max_non_cut:.2}/255 at frame {max_non_cut_frame} exceeds {:.1}/255",
            config.max_non_cut_luma_step
        ));
    }
    if !stray_jump_frames.is_empty() {
        failures.push(format!("stray frame jumps at {stray_jump_frames:?}"));
    }

    Ok(VideoQcReport {
        passed: failures.is_empty(),
        codec: stream.codec_name.clone(),
        pix_fmt: stream.pix_fmt.clone(),
        width: stream.width,
        height: stream.height,
        fps: stream.r_frame_rate.clone(),
        frames,
        duration_sec,
        size_bytes,
        cuts,
        blinks,
        max_non_cut_luma_step: max_non_cut,
        max_non_cut_frame,
        stray_jump_frames,
        failures,
    })
}

fn sheet_filter(config: &VideoQcConfig, frames: u32) -> String {
    let mut picks = Vec::new();
    let mut boundaries = vec![0_u32];
    boundaries.extend(config.planned_cuts.iter().copied());
    boundaries.push(frames);
    for w in boundaries.windows(2) {
        picks.push(u32::midpoint(w[0], w[1]));
    }
    if let Some(&first_cut) = config.planned_cuts.first() {
        picks.push(first_cut.saturating_sub(1));
        picks.push(first_cut);
    }
    picks.sort_unstable();
    picks.dedup();
    let select_expr = picks
        .iter()
        .map(|n| format!("eq(n\\,{n})"))
        .collect::<Vec<_>>()
        .join("+");
    let rows = (picks.len() as u32).div_ceil(2).max(1);
    format!("select='{select_expr}',scale=640:-1,tile=2x{rows}")
}

fn ffmpeg_error(error: &std::io::Error) -> QcError {
    QcError::ToolFailed {
        tool: "ffmpeg",
        message: error.to_string(),
    }
}

fn ensure_success(out: &std::process::Output) -> Result<(), QcError> {
    if !out.status.success() {
        return Err(QcError::ToolFailed {
            tool: "ffmpeg",
            message: String::from_utf8_lossy(&out.stderr).into_owned(),
        });
    }
    Ok(())
}

#[derive(Debug)]
struct Measurement {
    luma: f32,
    difference: f32,
}

// signalstats already computes the mean absolute luma difference from the
// previous frame (YDIF). Do not recompute it with a second filter chain.
fn measure(video: &Path, sheet: Option<(&Path, String)>) -> Result<Vec<Measurement>, QcError> {
    let stats = "scale=320:-1,signalstats,metadata=print:file=-";
    let mut cmd = Command::new("ffmpeg");
    cmd.args(["-v", "error", "-nostdin", "-xerror", "-y", "-i"])
        .arg(video);
    if let Some((sheet, tiles)) = sheet {
        let graph = format!("[0:v:0]split=2[a][b];[a]{stats}[stats];[b]{tiles}[tiles]");
        cmd.args([
            "-filter_complex",
            &graph,
            "-map",
            "[tiles]",
            "-frames:v",
            "1",
            "-fps_mode",
            "passthrough",
        ])
        .arg(sheet)
        .args(["-map", "[stats]"]);
    } else {
        cmd.args(["-map", "0:v:0", "-vf", stats]);
    }
    let mut child = cmd
        .args(["-f", "null", "-"])
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| ffmpeg_error(&error))?;
    let pipe = child.stdout.take().ok_or_else(|| QcError::ToolFailed {
        tool: "ffmpeg",
        message: "no statistics pipe".to_owned(),
    })?;
    // Drain both pipes. Keep only the two measurements per frame even for
    // long films, and include FFmpeg's own diagnostic on decode failure.
    let reader = std::thread::spawn(move || read_measurements(BufReader::new(pipe)));
    let out = child
        .wait_with_output()
        .map_err(|error| ffmpeg_error(&error))?;
    let result = reader.join().map_err(|_panic| QcError::ToolFailed {
        tool: "ffmpeg",
        message: "statistics reader panicked".to_owned(),
    })?;
    ensure_success(&out)?;
    result
}

fn read_measurements<R: BufRead>(mut input: R) -> Result<Vec<Measurement>, QcError> {
    let invalid = || QcError::ToolFailed {
        tool: "ffmpeg",
        message: "incomplete frame statistics".to_owned(),
    };
    let mut trace = Vec::new();
    let mut line = String::new();
    let mut luma = None;
    while input
        .read_line(&mut line)
        .map_err(|error| ffmpeg_error(&error))?
        > 0
    {
        if let Some(value) = line.strip_prefix("lavfi.signalstats.YAVG=") {
            if luma.is_some() {
                return Err(invalid());
            }
            luma = Some(value.trim().parse::<f32>().map_err(|_parse| invalid())?);
        } else if let Some(value) = line.strip_prefix("lavfi.signalstats.YDIF=") {
            trace.push(Measurement {
                luma: luma.take().ok_or_else(invalid)?,
                difference: value.trim().parse().map_err(|_parse| invalid())?,
            });
        }
        line.clear();
    }
    if trace.is_empty() || luma.is_some() {
        return Err(invalid());
    }
    Ok(trace)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn screen_fill_detects_bright_backdrop_corner_leak() {
        let mut clean = RgbaImage::from_pixel(200, 120, image::Rgba([22, 22, 24, 255]));
        assert!(check_screen_fill(&clean, 0.02).passed);

        // Paint bright studio room backdrop into top-left corner
        for y in 0..10 {
            for x in 0..12 {
                clean.put_pixel(x, y, image::Rgba([230, 225, 220, 255]));
            }
        }
        assert!(!check_screen_fill(&clean, 0.02).passed);
    }

    #[test]
    fn legibility_checks_contrast_span() {
        let flat = RgbaImage::from_pixel(100, 100, image::Rgba([30, 30, 30, 255]));
        assert!(!check_legibility(&flat, ThemeMode::Dark).passed);

        let mut crisp = flat;
        for y in 20..30 {
            for x in 10..90 {
                crisp.put_pixel(x, y, image::Rgba([230, 230, 230, 255]));
            }
        }
        assert!(check_legibility(&crisp, ThemeMode::Dark).passed);
    }

    #[test]
    fn contact_sheet_tiles_frames_with_expected_geometry() {
        let f1 = RgbaImage::from_pixel(160, 90, image::Rgba([40, 40, 40, 255]));
        let f2 = RgbaImage::from_pixel(160, 90, image::Rgba([80, 80, 80, 255]));
        let f3 = RgbaImage::from_pixel(320, 180, image::Rgba([120, 120, 120, 255]));
        let sheet = build_contact_sheet(
            &[f1, f2, f3],
            ContactSheetOptions {
                cols: 2,
                tile_width: 160,
                gap_px: 4,
            },
        )
        .unwrap();
        assert_eq!(sheet.dimensions(), (324, 184));
        // Same-aspect frames fill their cells edge-to-edge without pillar/letterboxing.
        assert_eq!(*sheet.get_pixel(0, 0), image::Rgba([40, 40, 40, 255]));
        assert_eq!(*sheet.get_pixel(159, 89), image::Rgba([40, 40, 40, 255]));
        assert_eq!(*sheet.get_pixel(164, 0), image::Rgba([80, 80, 80, 255]));
        assert_eq!(*sheet.get_pixel(0, 94), image::Rgba([120, 120, 120, 255]));
        assert_eq!(
            *sheet.get_pixel(159, 183),
            image::Rgba([120, 120, 120, 255])
        );
    }

    #[test]
    fn contact_sheet_pillarboxes_portrait_frame_in_landscape_cell() {
        let landscape = RgbaImage::from_pixel(160, 90, image::Rgba([50, 60, 70, 255]));
        let portrait = RgbaImage::from_pixel(90, 180, image::Rgba([200, 100, 40, 255]));
        let sheet = build_contact_sheet(
            &[landscape, portrait],
            ContactSheetOptions {
                cols: 2,
                tile_width: 160,
                gap_px: 4,
            },
        )
        .unwrap();
        assert_eq!(sheet.dimensions(), (324, 90));
        // Portrait 1:2 inside 160x90 cell fits to 45x90 at dx = (160 - 45) / 2 = 57.
        let cell_x = 164;
        assert_eq!(*sheet.get_pixel(cell_x, 45), CONTACT_SHEET_BG);
        assert_eq!(*sheet.get_pixel(cell_x + 56, 45), CONTACT_SHEET_BG);
        assert_eq!(
            *sheet.get_pixel(cell_x + 57, 45),
            image::Rgba([200, 100, 40, 255])
        );
        assert_eq!(
            *sheet.get_pixel(cell_x + 57 + 44, 0),
            image::Rgba([200, 100, 40, 255])
        );
        assert_eq!(
            *sheet.get_pixel(cell_x + 57 + 44, 89),
            image::Rgba([200, 100, 40, 255])
        );
        assert_eq!(*sheet.get_pixel(cell_x + 57 + 45, 45), CONTACT_SHEET_BG);
        assert_eq!(*sheet.get_pixel(cell_x + 159, 45), CONTACT_SHEET_BG);
    }

    #[test]
    fn contact_sheet_letterboxes_wide_frame_in_square_cell() {
        let square = RgbaImage::from_pixel(100, 100, image::Rgba([40, 80, 120, 255]));
        let wide = RgbaImage::from_pixel(200, 100, image::Rgba([210, 180, 50, 255]));
        let sheet = build_contact_sheet(
            &[square, wide],
            ContactSheetOptions {
                cols: 2,
                tile_width: 100,
                gap_px: 4,
            },
        )
        .unwrap();
        assert_eq!(sheet.dimensions(), (204, 100));
        // Wide 2:1 inside 100x100 cell fits to 100x50 at dy = (100 - 50) / 2 = 25.
        let cell_x = 104;
        assert_eq!(*sheet.get_pixel(cell_x + 50, 0), CONTACT_SHEET_BG);
        assert_eq!(*sheet.get_pixel(cell_x + 50, 24), CONTACT_SHEET_BG);
        assert_eq!(
            *sheet.get_pixel(cell_x, 25),
            image::Rgba([210, 180, 50, 255])
        );
        assert_eq!(
            *sheet.get_pixel(cell_x + 99, 74),
            image::Rgba([210, 180, 50, 255])
        );
        assert_eq!(*sheet.get_pixel(cell_x + 50, 75), CONTACT_SHEET_BG);
        assert_eq!(*sheet.get_pixel(cell_x + 50, 99), CONTACT_SHEET_BG);
    }
}
