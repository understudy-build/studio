use std::fs;
use std::io::{self, BufWriter, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Instant;

use clap::{Parser, Subcommand, ValueEnum};
use image::RgbaImage;
use thiserror::Error;
use understudy_build_chrome::{
    BrowserChromeSpec, ChromeError, ChromeTheme, DeviceFrameOptions, MediaFit,
    render_browser_chrome, render_device_frame, stitch_slices,
};
use understudy_build_device::{DeviceError, DeviceId, FrameSvgOptions};
use understudy_build_lens::{HdriError, HdriImage, LensConfig, LensEngine, LensError, write_rgb24};
use understudy_build_optics::{
    EasingKind, HandheldSpec, OpticsError, ParamCurve, ShotList, ShotSpec, ThemeMode, Timeline,
};
use understudy_build_qc::{
    ContactSheetOptions, QcError, VideoQcConfig, build_contact_sheet, check_legibility,
    check_screen_fill, verify_video,
};

#[derive(Debug, Error)]
enum CliError {
    #[error("{0}")]
    Device(#[from] DeviceError),
    #[error("{0}")]
    Optics(#[from] OpticsError),
    #[error("{0}")]
    Chrome(#[from] ChromeError),
    #[error("{0}")]
    Lens(#[from] LensError),
    #[error("{0}")]
    Hdri(#[from] HdriError),
    #[error("{0}")]
    Qc(#[from] QcError),
    #[error("image error: {0}")]
    Image(#[from] image::ImageError),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] io::Error),
    #[error("{0}")]
    Usage(String),
}

#[derive(Parser)]
#[command(
    name = "studio",
    about = "Composable Rust primitives for framing, photographing, filming, and verifying software."
)]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Clone, Copy, ValueEnum)]
enum CliTheme {
    Dark,
    Light,
}

impl From<CliTheme> for ThemeMode {
    fn from(v: CliTheme) -> Self {
        match v {
            CliTheme::Dark => ThemeMode::Dark,
            CliTheme::Light => ThemeMode::Light,
        }
    }
}

impl From<CliTheme> for ChromeTheme {
    fn from(v: CliTheme) -> Self {
        match v {
            CliTheme::Dark => ChromeTheme::Dark,
            CliTheme::Light => ChromeTheme::Light,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum CliFit {
    Cover,
    Contain,
}

impl From<CliFit> for MediaFit {
    fn from(v: CliFit) -> Self {
        match v {
            CliFit::Cover => MediaFit::Cover,
            CliFit::Contain => MediaFit::Contain,
        }
    }
}

#[derive(Subcommand)]
enum Commands {
    /// List supported hardware specs and viewport sizes.
    Devices,
    /// Render a deterministic 2D SVG or PNG hardware frame.
    Frame {
        #[arg(long, default_value = "macbook-pro-14")]
        device: String,
        #[arg(long)]
        input: Option<PathBuf>,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long)]
        svg: bool,
        #[arg(long, default_value_t = 24.0)]
        padding: f32,
        #[arg(long, default_value_t = 1.0)]
        scale: f32,
        #[arg(long, value_enum, default_value_t = CliFit::Cover)]
        fit: CliFit,
        #[arg(long)]
        bg: Option<String>,
    },
    /// Stitch 2x viewport capture slices from slices.json into one full-page PNG.
    Stitch {
        manifest: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
    },
    /// Validate a declarative shots.json file and print its timeline and cut frames.
    Validate { shots: PathBuf },
    /// Render a single 3D optical photograph of a page on a device screen.
    Photo {
        #[arg(long)]
        page: PathBuf,
        #[arg(long)]
        hdri: Option<PathBuf>,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long, default_value = "macbook-pro-14")]
        device: String,
        #[arg(long, default_value_t = 1920)]
        width: u32,
        #[arg(long, default_value_t = 1080)]
        height: u32,
        #[arg(long, default_value_t = -14.0, allow_hyphen_values = true)]
        yaw: f32,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        aim_u: f32,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        aim_v: f32,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        focus_u: f32,
        #[arg(long, default_value_t = 0.0, allow_hyphen_values = true)]
        focus_v: f32,
        #[arg(long, default_value_t = 0.96)]
        dist_scale: f32,
        #[arg(long, default_value_t = 2.8)]
        f_number: f32,
        #[arg(long, default_value_t = 0.0)]
        scroll: f32,
        #[arg(long, default_value_t = 2578.0)]
        page_height_pt: f32,
        #[arg(long)]
        domain: Option<String>,
        #[arg(long, value_enum, default_value_t = CliTheme::Dark)]
        theme: CliTheme,
        #[arg(long)]
        no_chrome: bool,
        #[arg(long)]
        align_top: bool,
    },
    /// Render start and end preview frames for every shot plus a contact sheet and QC summary.
    Preview {
        shots: PathBuf,
        #[arg(long)]
        page: Option<PathBuf>,
        #[arg(long)]
        hdri: Option<PathBuf>,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long)]
        frames_dir: Option<PathBuf>,
        #[arg(long, default_value_t = 960)]
        width: u32,
        #[arg(long, default_value_t = 540)]
        height: u32,
    },
    /// Render all frames offline on GPU, streaming raw RGB24 to stdout (--raw) or encoding MP4 via ffmpeg.
    Render {
        shots: PathBuf,
        #[arg(long)]
        page: Option<PathBuf>,
        #[arg(long)]
        hdri: Option<PathBuf>,
        #[arg(short, long)]
        out: Option<PathBuf>,
        #[arg(long)]
        web_out: Option<PathBuf>,
        #[arg(long, default_value_t = 14)]
        crf: u8,
        #[arg(long)]
        raw: bool,
    },
    /// Verify an encoded MP4 with ffprobe, signalstats, tblend, and optional contact sheet.
    Qc {
        video: PathBuf,
        #[arg(long)]
        shots: Option<PathBuf>,
        #[arg(long)]
        contact_sheet: Option<PathBuf>,
    },
}

fn main() {
    if let Err(err) = run() {
        eprintln!("error: {err}");
        std::process::exit(1);
    }
}

fn run() -> Result<(), CliError> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Devices => cmd_devices(),
        Commands::Frame {
            device,
            input,
            out,
            svg,
            padding,
            scale,
            fit,
            bg,
        } => cmd_frame(device, input, out, svg, padding, scale, fit, bg),
        Commands::Stitch { manifest, out } => cmd_stitch(&manifest, &out),
        Commands::Validate { shots } => cmd_validate(&shots),
        Commands::Photo {
            page,
            hdri,
            out,
            device,
            width,
            height,
            yaw,
            aim_u,
            aim_v,
            focus_u,
            focus_v,
            dist_scale,
            f_number,
            scroll,
            page_height_pt,
            domain,
            theme,
            no_chrome,
            align_top,
        } => cmd_photo(PhotoArgs {
            page,
            hdri,
            out,
            device,
            width,
            height,
            yaw,
            aim_u,
            aim_v,
            focus_u,
            focus_v,
            dist_scale,
            f_number,
            scroll,
            page_height_pt,
            domain,
            theme,
            no_chrome,
            align_top,
        }),
        Commands::Preview {
            shots,
            page,
            hdri,
            out,
            frames_dir,
            width,
            height,
        } => cmd_preview(&shots, page, hdri, &out, frames_dir, (width, height)),
        Commands::Render {
            shots,
            page,
            hdri,
            out,
            web_out,
            crf,
            raw,
        } => cmd_render(&shots, page, hdri, out, web_out, crf, raw),
        Commands::Qc {
            video,
            shots,
            contact_sheet,
        } => cmd_qc(&video, shots.as_deref(), contact_sheet),
    }
}

fn cmd_devices() -> Result<(), CliError> {
    println!(
        "{:<20} {:<26} {:<13} {:<15} SCREEN (MM)",
        "ID", "LABEL", "SCREEN (PT)", "PAGE VIEW (PT)"
    );
    for &id in DeviceId::ALL {
        let s = id.spec();
        let pv = s.page_viewport_pt(true);
        println!(
            "{:<20} {:<26} {:>4.0}x{:<7.0} {:>4.0}x{:<9.0} {:.1}x{:.1}",
            s.id.slug(),
            s.label,
            s.screen_pt.width,
            s.screen_pt.height,
            pv.width,
            pv.height,
            s.screen_mm.width,
            s.screen_mm.height
        );
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn cmd_frame(
    device: String,
    input: Option<PathBuf>,
    out: PathBuf,
    svg: bool,
    padding: f32,
    scale: f32,
    fit: CliFit,
    bg: Option<String>,
) -> Result<(), CliError> {
    let spec = device.parse::<DeviceId>()?.spec();
    if let Some(parent) = out.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    if svg {
        let opts = FrameSvgOptions {
            padding_pt: padding,
            transparent_bg: bg.is_none(),
            background: bg.unwrap_or_else(|| "#f4f4f5".to_string()),
            ..Default::default()
        };
        fs::write(&out, spec.to_svg(&opts))?;
        println!("wrote SVG frame {}", out.display());
        return Ok(());
    }
    let content = match input {
        Some(p) => Some(image::open(&p)?.to_rgba8()),
        None => None,
    };
    let opts = DeviceFrameOptions {
        scale,
        padding_pt: padding,
        transparent_bg: bg.is_none(),
        background: bg.unwrap_or_else(|| "#f4f4f5".to_string()),
        fit: fit.into(),
    };
    let rendered = render_device_frame(&spec, content.as_ref(), &opts)?;
    rendered.save(&out)?;
    println!(
        "wrote {}x{} PNG frame {}",
        rendered.width(),
        rendered.height(),
        out.display()
    );
    Ok(())
}

fn cmd_stitch(manifest: &Path, out: &Path) -> Result<(), CliError> {
    let img = stitch_slices(manifest)?;
    if let Some(parent) = out.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    img.save(out)?;
    println!("stitched {}x{} -> {}", img.width(), img.height(), out.display());
    Ok(())
}

fn load_timeline(path: &Path) -> Result<Timeline, CliError> {
    let raw = fs::read_to_string(path)?;
    let list: ShotList = serde_json::from_str(&raw)?;
    Ok(Timeline::build(list)?)
}

fn cmd_validate(shots_path: &Path) -> Result<(), CliError> {
    let tl = load_timeline(shots_path)?;
    println!(
        "valid: {} shots, {} frames ({:.2}s @ {} fps, {}x{}, device={})",
        tl.spans().len(),
        tl.total_frames(),
        tl.duration_sec(),
        tl.spec().fps,
        tl.spec().width,
        tl.spec().height,
        tl.device().id.slug()
    );
    println!("planned cuts: {:?}", tl.cut_frames());
    for s in tl.spans() {
        println!(
            "  #{:<2} {:<44} {:>5}f ({:.2}s) scroll={:.0}px/s",
            s.index + 1,
            s.name,
            s.frame_count,
            s.duration_sec,
            s.scroll_speed_pt_per_sec
        );
    }
    for w in tl.warnings() {
        println!("warning: {w}");
    }
    Ok(())
}

struct PhotoArgs {
    page: PathBuf,
    hdri: Option<PathBuf>,
    out: PathBuf,
    device: String,
    width: u32,
    height: u32,
    yaw: f32,
    aim_u: f32,
    aim_v: f32,
    focus_u: f32,
    focus_v: f32,
    dist_scale: f32,
    f_number: f32,
    scroll: f32,
    page_height_pt: f32,
    domain: Option<String>,
    theme: CliTheme,
    no_chrome: bool,
    align_top: bool,
}

fn cmd_photo(args: PhotoArgs) -> Result<(), CliError> {
    let device_id = args.device.parse::<DeviceId>()?;
    let theme: ThemeMode = args.theme.into();
    let list = ShotList {
        device: device_id,
        width: args.width,
        height: args.height,
        fps: 30,
        vfov_deg: 36.0,
        lid_tilt_deg: None,
        page_height_pt: args.page_height_pt,
        include_chrome: !args.no_chrome,
        domain: args.domain.clone(),
        theme,
        hdri_rot_rad: 3.65,
        hdri_exposure: 0.65,
        glare: 0.09,
        screen_brightness: 0.94,
        handheld: HandheldSpec {
            enabled: false,
            ..Default::default()
        },
        page_image: None,
        hdri_path: None,
        shots: vec![ShotSpec {
            name: "photo".to_string(),
            move_label: "Still".to_string(),
            duration_sec: 1.0,
            aim_u: ParamCurve::Const(args.aim_u),
            aim_v: ParamCurve::Const(args.aim_v),
            focus_u: ParamCurve::Const(args.focus_u),
            focus_v: ParamCurve::Const(args.focus_v),
            yaw_deg: ParamCurve::Const(args.yaw),
            dist_scale: ParamCurve::Const(args.dist_scale),
            f_number: ParamCurve::Const(args.f_number),
            scroll_pt: ParamCurve::Const(args.scroll),
            roll_deg: ParamCurve::Const(0.0),
            easing: EasingKind::Linear,
            rack_window: None,
            align_top: args.align_top,
        }],
    };
    let tl = Timeline::build(list)?;
    let mut engine = build_engine(&tl, &args.page, args.hdri.as_deref(), (args.width, args.height))?;
    let cam = tl.frame(0)?;
    let img = engine.render_image(&cam)?;
    if let Some(parent) = args.out.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    img.save(&args.out)?;
    let fill = check_screen_fill(&img, 0.02);
    let leg = check_legibility(&img, theme);
    println!(
        "rendered {}x{} photo -> {} (fill: {}, legibility: {})",
        img.width(),
        img.height(),
        args.out.display(),
        fill.note,
        leg.note
    );
    Ok(())
}

fn resolve_asset_path(
    override_path: Option<PathBuf>,
    spec_path: Option<&str>,
    shots_path: &Path,
    flag_name: &str,
) -> Result<PathBuf, CliError> {
    if let Some(p) = override_path {
        return Ok(p);
    }
    if let Some(s) = spec_path {
        let p = PathBuf::from(s);
        if p.is_absolute() {
            return Ok(p);
        }
        return Ok(shots_path.parent().unwrap_or_else(|| Path::new(".")).join(p));
    }
    Err(CliError::Usage(format!(
        "missing {flag_name}: pass --{flag_name} or set it in shots.json"
    )))
}

fn build_engine(
    tl: &Timeline,
    page_path: &Path,
    hdri_path: Option<&Path>,
    dims: (u32, u32),
) -> Result<LensEngine, CliError> {
    let page_image = image::open(page_path)?.to_rgba8();
    let hdri = match hdri_path {
        Some(p) => HdriImage::load(p)?,
        None => HdriImage::synthetic_studio(256, 128),
    };
    let spec = tl.spec();
    let chrome_image = if spec.include_chrome && tl.device().browser_chrome_pt.is_some() {
        let chrome_theme = match spec.theme {
            ThemeMode::Dark => ChromeTheme::Dark,
            ThemeMode::Light => ChromeTheme::Light,
        };
        Some(render_browser_chrome(&BrowserChromeSpec {
            domain: spec
                .domain
                .clone()
                .unwrap_or_else(|| "understudy.build".to_string()),
            theme: chrome_theme,
            ..Default::default()
        })?)
    } else {
        None
    };

    Ok(LensEngine::new(LensConfig {
        device: tl.device(),
        page_image,
        chrome_image,
        hdri,
        width: dims.0,
        height: dims.1,
        page_height_pt: spec.page_height_pt,
        include_chrome: spec.include_chrome,
        theme: spec.theme,
        lid_tilt_rad: tl.lid_tilt_rad(),
        hdri_rot_rad: spec.hdri_rot_rad,
        hdri_exposure: spec.hdri_exposure,
        glare: spec.glare,
        screen_brightness: spec.screen_brightness,
        grain_strength: 0.026,
    })?)
}

fn cmd_preview(
    shots_path: &Path,
    page_override: Option<PathBuf>,
    hdri_override: Option<PathBuf>,
    out_sheet: &Path,
    frames_dir: Option<PathBuf>,
    dims: (u32, u32),
) -> Result<(), CliError> {
    let t0 = Instant::now();
    let tl = load_timeline(shots_path)?;
    let page_path = resolve_asset_path(
        page_override,
        tl.spec().page_image.as_deref(),
        shots_path,
        "page",
    )?;
    let hdri_path = match hdri_override {
        Some(p) => Some(p),
        None => tl.spec().hdri_path.as_deref().map(|s| {
            let p = PathBuf::from(s);
            if p.is_absolute() {
                p
            } else {
                shots_path.parent().unwrap_or_else(|| Path::new(".")).join(p)
            }
        }),
    };

    let mut engine = build_engine(&tl, &page_path, hdri_path.as_deref(), dims)?;
    if let Some(dir) = &frames_dir {
        fs::create_dir_all(dir)?;
    }

    let mut preview_frames: Vec<RgbaImage> = Vec::with_capacity(tl.spans().len() * 2);
    let mut fill_failures = 0usize;

    for span in tl.spans() {
        let start_f = span.start_frame;
        let end_f = span.start_frame + span.frame_count - 1;
        for (label, fi) in [("start", start_f), ("end", end_f)] {
            let cam = tl.frame_at_size(fi, dims)?;
            let img = engine.render_image(&cam)?;
            let fill = check_screen_fill(&img, 0.02);
            let leg = check_legibility(&img, tl.spec().theme);
            if !fill.passed {
                fill_failures += 1;
            }
            if let Some(dir) = &frames_dir {
                img.save(dir.join(format!("shot-{}-{label}.png", span.index + 1)))?;
            }
            eprintln!(
                "shot {} ({label:>5}, f={fi:<3}): dist={:.3}m focus={:.3}m fill={} contrast={}",
                span.index + 1,
                cam.dist_m,
                cam.focus_dist_m,
                if fill.passed { "ok" } else { "LEAK" },
                leg.contrast_span
            );
            preview_frames.push(img);
        }
    }

    let sheet = build_contact_sheet(
        &preview_frames,
        ContactSheetOptions {
            cols: 2,
            tile_width: 720,
            gap_px: 4,
        },
    )?;
    if let Some(parent) = out_sheet.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    sheet.save(out_sheet)?;
    println!(
        "preview ready in {:.2}s ({} frames, {} screen-fill warnings) -> {}",
        t0.elapsed().as_secs_f32(),
        preview_frames.len(),
        fill_failures,
        out_sheet.display()
    );
    Ok(())
}

fn cmd_render(
    shots_path: &Path,
    page_override: Option<PathBuf>,
    hdri_override: Option<PathBuf>,
    out_mp4: Option<PathBuf>,
    web_out: Option<PathBuf>,
    crf: u8,
    raw_stdout: bool,
) -> Result<(), CliError> {
    if !raw_stdout && out_mp4.is_none() {
        return Err(CliError::Usage(
            "pass either --out <film.mp4> or --raw (streams RGB24 to stdout)".to_string(),
        ));
    }
    let t0 = Instant::now();
    let tl = load_timeline(shots_path)?;
    let page_path = resolve_asset_path(
        page_override,
        tl.spec().page_image.as_deref(),
        shots_path,
        "page",
    )?;
    let hdri_path = match hdri_override {
        Some(p) => Some(p),
        None => tl.spec().hdri_path.as_deref().map(|s| {
            let p = PathBuf::from(s);
            if p.is_absolute() {
                p
            } else {
                shots_path.parent().unwrap_or_else(|| Path::new(".")).join(p)
            }
        }),
    };

    let dims = (tl.spec().width, tl.spec().height);
    let mut engine = build_engine(&tl, &page_path, hdri_path.as_deref(), dims)?;
    let total = tl.total_frames();
    let mut rgb_scratch = Vec::with_capacity((dims.0 * dims.1 * 3) as usize);

    if raw_stdout {
        let stdout = io::stdout();
        let mut writer = BufWriter::new(stdout.lock());
        for f in 0..total {
            let cam = tl.frame(f)?;
            let rgba = engine.render_rgba(&cam)?;
            write_rgb24(&rgba, &mut rgb_scratch, &mut writer)?;
        }
        writer.flush()?;
        return Ok(());
    }

    let mp4_path = out_mp4.expect("checked above");
    if let Some(parent) = mp4_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    let mut ff = Command::new("ffmpeg")
        .args([
            "-y",
            "-f",
            "rawvideo",
            "-pix_fmt",
            "rgb24",
            "-s",
            &format!("{}x{}", dims.0, dims.1),
            "-r",
            &tl.spec().fps.to_string(),
            "-i",
            "-",
            "-vf",
            "scale=in_range=full:out_range=tv,format=yuv420p",
            "-c:v",
            "libx264",
            "-preset",
            "slow",
            "-crf",
            &crf.to_string(),
            "-pix_fmt",
            "yuv420p",
            "-color_range",
            "tv",
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-movflags",
            "+faststart",
        ])
        .arg(&mp4_path)
        .stdin(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;

    {
        let stdin = ff.stdin.take().expect("piped stdin");
        let mut writer = BufWriter::new(stdin);
        for f in 0..total {
            let cam = tl.frame(f)?;
            let rgba = engine.render_rgba(&cam)?;
            write_rgb24(&rgba, &mut rgb_scratch, &mut writer)?;
            if (f + 1) % 60 == 0 || f + 1 == total {
                eprintln!(
                    "rendered {}/{total} frames ({:.1}s, {:.1} fps)",
                    f + 1,
                    t0.elapsed().as_secs_f32(),
                    (f + 1) as f32 / t0.elapsed().as_secs_f32().max(0.01)
                );
            }
        }
        writer.flush()?;
    }

    let status = ff.wait()?;
    if !status.success() {
        return Err(CliError::Usage(format!("ffmpeg exited with {status}")));
    }

    if let Some(web_path) = web_out {
        if let Some(parent) = web_path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let web_status = Command::new("ffmpeg")
            .args([
                "-y",
                "-i",
                &mp4_path.to_string_lossy(),
                "-c:v",
                "libx264",
                "-preset",
                "slow",
                "-crf",
                "22",
                "-pix_fmt",
                "yuv420p",
                "-color_range",
                "tv",
                "-colorspace",
                "bt709",
                "-color_primaries",
                "bt709",
                "-color_trc",
                "bt709",
                "-movflags",
                "+faststart",
            ])
            .arg(&web_path)
            .status()?;
        if !web_status.success() {
            return Err(CliError::Usage(format!(
                "ffmpeg web encode exited with {web_status}"
            )));
        }
        println!("wrote web copy -> {}", web_path.display());
    }

    println!(
        "rendered {total} frames in {:.2}s -> {}",
        t0.elapsed().as_secs_f32(),
        mp4_path.display()
    );
    Ok(())
}

fn cmd_qc(
    video: &Path,
    shots: Option<&Path>,
    contact_sheet: Option<PathBuf>,
) -> Result<(), CliError> {
    let mut cfg = VideoQcConfig {
        contact_sheet_out: contact_sheet,
        ..Default::default()
    };
    if let Some(sp) = shots {
        let tl = load_timeline(sp)?;
        cfg.expected_frames = Some(tl.total_frames());
        cfg.expected_fps = Some(tl.spec().fps);
        cfg.planned_cuts = tl.cut_frames().to_vec();
    }
    let report = verify_video(video, &cfg)?;
    println!("{}", serde_json::to_string_pretty(&report)?);
    if !report.passed {
        return Err(CliError::Usage(format!(
            "QC failed: {}",
            report.failures.join("; ")
        )));
    }
    Ok(())
}
