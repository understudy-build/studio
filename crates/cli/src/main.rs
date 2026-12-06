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
use understudy_build_device::{ChassisFinish, DeviceError, DeviceId, FrameSvgOptions};
use understudy_build_lens::{
    GpuContext, HdriError, HdriImage, LensConfig, LensEngine, LensError, YuvFormat, write_rgb24,
};
use understudy_build_optics::{
    EasingKind, HandheldSpec, OpticsError, ParamCurve, PhotoRecipe, PhotoRecipeOptions, ShotList,
    ShotSpec, ThemeMode, Timeline,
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

#[derive(Clone, Copy, ValueEnum)]
enum CliEncoder {
    X264,
    Videotoolbox,
}

#[derive(Clone, Copy, ValueEnum)]
enum CliPreset {
    Ultrafast,
    Superfast,
    Veryfast,
    Fast,
    Medium,
    Slow,
}

impl CliPreset {
    fn as_str(self) -> &'static str {
        match self {
            Self::Ultrafast => "ultrafast",
            Self::Superfast => "superfast",
            Self::Veryfast => "veryfast",
            Self::Fast => "fast",
            Self::Medium => "medium",
            Self::Slow => "slow",
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum CliFinish {
    SpaceBlack,
    Silver,
}

impl From<CliFinish> for ChassisFinish {
    fn from(v: CliFinish) -> Self {
        match v {
            CliFinish::SpaceBlack => ChassisFinish::SpaceBlack,
            CliFinish::Silver => ChassisFinish::Silver,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum CliRecipe {
    StraightOn,
    LowCloseup,
    TextMacro,
    EdgeMacro,
    SquareShallow,
    DeskThreeQuarter,
    FullDevice,
}

impl From<CliRecipe> for PhotoRecipe {
    fn from(v: CliRecipe) -> Self {
        match v {
            CliRecipe::StraightOn => PhotoRecipe::StraightOn,
            CliRecipe::LowCloseup => PhotoRecipe::LowCloseup,
            CliRecipe::TextMacro => PhotoRecipe::TextMacro,
            CliRecipe::EdgeMacro => PhotoRecipe::EdgeMacro,
            CliRecipe::SquareShallow => PhotoRecipe::SquareShallow,
            CliRecipe::DeskThreeQuarter => PhotoRecipe::DeskThreeQuarter,
            CliRecipe::FullDevice => PhotoRecipe::FullDevice,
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
        #[arg(long)]
        desk_tex: Option<PathBuf>,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long, default_value = "macbook-pro-14")]
        device: String,
        #[arg(long, value_enum)]
        recipe: Option<CliRecipe>,
        #[arg(long, value_enum, default_value_t = CliFinish::SpaceBlack)]
        finish: CliFinish,
        #[arg(long, default_value_t = 1920)]
        width: u32,
        #[arg(long, default_value_t = 1080)]
        height: u32,
        #[arg(long, allow_hyphen_values = true)]
        yaw: Option<f32>,
        #[arg(long, allow_hyphen_values = true)]
        pitch: Option<f32>,
        #[arg(long, allow_hyphen_values = true)]
        tilt: Option<f32>,
        #[arg(long, allow_hyphen_values = true)]
        aim_u: Option<f32>,
        #[arg(long, allow_hyphen_values = true)]
        aim_v: Option<f32>,
        #[arg(long, allow_hyphen_values = true)]
        focus_u: Option<f32>,
        #[arg(long, allow_hyphen_values = true)]
        focus_v: Option<f32>,
        #[arg(long)]
        dist_scale: Option<f32>,
        #[arg(long)]
        dist_h: Option<f32>,
        #[arg(long)]
        f_number: Option<f32>,
        #[arg(long, default_value_t = 0.0)]
        scroll: f32,
        #[arg(long, default_value_t = 2578.0)]
        page_height_pt: f32,
        #[arg(long)]
        hdri_rot: Option<f32>,
        #[arg(long)]
        domain: Option<String>,
        #[arg(long, value_enum, default_value_t = CliTheme::Dark)]
        theme: CliTheme,
        #[arg(long)]
        no_chrome: bool,
        #[arg(long)]
        align_top: bool,
        #[arg(long)]
        unclamped: bool,
    },
    /// Render start and end preview frames for every shot plus a contact sheet and QC summary.
    Preview {
        shots: PathBuf,
        #[arg(long)]
        page: Option<PathBuf>,
        #[arg(long)]
        hdri: Option<PathBuf>,
        #[arg(long)]
        desk_tex: Option<PathBuf>,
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
        #[arg(long)]
        desk_tex: Option<PathBuf>,
        #[arg(short, long)]
        out: Option<PathBuf>,
        #[arg(long)]
        web_out: Option<PathBuf>,
        #[arg(long, value_enum, default_value_t = CliEncoder::X264)]
        encoder: CliEncoder,
        #[arg(long, value_enum, default_value_t = CliPreset::Slow)]
        preset: CliPreset,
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
            desk_tex,
            out,
            device,
            recipe,
            finish,
            width,
            height,
            yaw,
            pitch,
            tilt,
            aim_u,
            aim_v,
            focus_u,
            focus_v,
            dist_scale,
            dist_h,
            f_number,
            scroll,
            page_height_pt,
            hdri_rot,
            domain,
            theme,
            no_chrome,
            align_top,
            unclamped,
        } => cmd_photo(PhotoArgs {
            page,
            hdri,
            desk_tex,
            out,
            device,
            recipe,
            finish,
            width,
            height,
            yaw,
            pitch,
            tilt,
            aim_u,
            aim_v,
            focus_u,
            focus_v,
            dist_scale,
            dist_h,
            f_number,
            scroll,
            page_height_pt,
            hdri_rot,
            domain,
            theme,
            no_chrome,
            align_top,
            unclamped,
        }),
        Commands::Preview {
            shots,
            page,
            hdri,
            desk_tex,
            out,
            frames_dir,
            width,
            height,
        } => cmd_preview(&shots, page, hdri, desk_tex, &out, frames_dir, (width, height)),
        Commands::Render {
            shots,
            page,
            hdri,
            desk_tex,
            out,
            web_out,
            encoder,
            preset,
            crf,
            raw,
        } => cmd_render(RenderArgs {
            shots,
            page,
            hdri,
            desk_tex,
            out,
            web_out,
            encoder,
            preset,
            crf,
            raw,
        }),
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
    desk_tex: Option<PathBuf>,
    out: PathBuf,
    device: String,
    recipe: Option<CliRecipe>,
    finish: CliFinish,
    width: u32,
    height: u32,
    yaw: Option<f32>,
    pitch: Option<f32>,
    tilt: Option<f32>,
    aim_u: Option<f32>,
    aim_v: Option<f32>,
    focus_u: Option<f32>,
    focus_v: Option<f32>,
    dist_scale: Option<f32>,
    dist_h: Option<f32>,
    f_number: Option<f32>,
    scroll: f32,
    page_height_pt: f32,
    hdri_rot: Option<f32>,
    domain: Option<String>,
    theme: CliTheme,
    no_chrome: bool,
    align_top: bool,
    unclamped: bool,
}

fn cmd_photo(args: PhotoArgs) -> Result<(), CliError> {
    let device_id = args.device.parse::<DeviceId>()?;
    let theme: ThemeMode = args.theme.into();
    let mut list = if let Some(recipe) = args.recipe {
        PhotoRecipe::from(recipe).into_shot_list(PhotoRecipeOptions {
            device: device_id,
            width: args.width,
            height: args.height,
            page_height_pt: args.page_height_pt,
            domain: args.domain.clone(),
            theme,
            include_chrome: !args.no_chrome,
            scroll_pt: args.scroll,
        })
    } else {
        ShotList {
            device: device_id,
            width: args.width,
            height: args.height,
            fps: 30,
            vfov_deg: 36.0,
            lid_tilt_deg: args.tilt,
            page_height_pt: args.page_height_pt,
            include_chrome: !args.no_chrome,
            domain: args.domain.clone(),
            theme,
            hdri_rot_rad: 3.65,
            hdri_exposure: 0.68,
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
                aim_u: ParamCurve::Const(args.aim_u.unwrap_or(0.0)),
                aim_v: ParamCurve::Const(args.aim_v.unwrap_or(0.0)),
                focus_u: ParamCurve::Const(args.focus_u.unwrap_or(0.0)),
                focus_v: ParamCurve::Const(args.focus_v.unwrap_or(0.0)),
                yaw_deg: ParamCurve::Const(args.yaw.unwrap_or(-14.0)),
                pitch_deg: args.pitch.map(ParamCurve::Const),
                dist_scale: ParamCurve::Const(args.dist_scale.unwrap_or(0.96)),
                dist_in_screen_heights: args.dist_h.map(ParamCurve::Const),
                f_number: ParamCurve::Const(args.f_number.unwrap_or(2.8)),
                scroll_pt: ParamCurve::Const(args.scroll),
                roll_deg: ParamCurve::Const(0.0),
                easing: EasingKind::Linear,
                rack_window: None,
                align_top: args.align_top,
                clamp_to_screen: !args.unclamped && args.dist_h.is_none(),
            }],
        }
    };

    // Apply any explicit CLI overrides on top of the recipe
    if let Some(t) = args.tilt {
        list.lid_tilt_deg = Some(t);
    }
    if let Some(rot) = args.hdri_rot {
        list.hdri_rot_rad = rot;
    }
    if let Some(shot) = list.shots.first_mut() {
        if let Some(y) = args.yaw {
            shot.yaw_deg = ParamCurve::Const(y);
        }
        if let Some(p) = args.pitch {
            shot.pitch_deg = Some(ParamCurve::Const(p));
        }
        if let Some(u) = args.aim_u {
            shot.aim_u = ParamCurve::Const(u);
        }
        if let Some(v) = args.aim_v {
            shot.aim_v = ParamCurve::Const(v);
        }
        if let Some(u) = args.focus_u {
            shot.focus_u = ParamCurve::Const(u);
        }
        if let Some(v) = args.focus_v {
            shot.focus_v = ParamCurve::Const(v);
        }
        if let Some(ds) = args.dist_scale {
            shot.dist_scale = ParamCurve::Const(ds);
            shot.dist_in_screen_heights = None;
        }
        if let Some(dh) = args.dist_h {
            shot.dist_in_screen_heights = Some(ParamCurve::Const(dh));
        }
        if let Some(f) = args.f_number {
            shot.f_number = ParamCurve::Const(f);
        }
        if args.unclamped {
            shot.clamp_to_screen = false;
        }
    }

    let render_chassis = args.recipe.is_some()
        || args.unclamped
        || args.desk_tex.is_some()
        || args.dist_h.is_some();

    let tl = Timeline::build(list)?;
    let mut engine = build_engine(
        &tl,
        EngineAssets {
            page_path: &args.page,
            hdri_path: args.hdri.as_deref(),
            desk_path: args.desk_tex.as_deref(),
            dims: (args.width, args.height),
            render_chassis,
            finish: args.finish.into(),
        },
    )?;
    let cam = tl.frame(0)?;
    let img = engine.render_image(&cam)?;
    if let Some(parent) = args.out.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    img.save(&args.out)?;
    let leg = check_legibility(&img, theme);
    if !render_chassis {
        let fill = check_screen_fill(&img, 0.02);
        println!(
            "rendered {}x{} photo -> {} (fill: {}, legibility: {})",
            img.width(),
            img.height(),
            args.out.display(),
            fill.note,
            leg.note
        );
    } else {
        println!(
            "rendered {}x{} 3D photo -> {} (dist={:.3}m, focus={:.3}m, legibility: {})",
            img.width(),
            img.height(),
            args.out.display(),
            cam.dist_m,
            cam.focus_dist_m,
            leg.note
        );
    }
    Ok(())
}

struct EngineAssets<'a> {
    page_path: &'a Path,
    hdri_path: Option<&'a Path>,
    desk_path: Option<&'a Path>,
    dims: (u32, u32),
    render_chassis: bool,
    finish: ChassisFinish,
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

fn build_engine(tl: &Timeline, assets: EngineAssets<'_>) -> Result<LensEngine, CliError> {
    let spec = tl.spec();
    let need_chrome = spec.include_chrome && tl.device().browser_chrome_pt.is_some();
    let domain = spec
        .domain
        .clone()
        .unwrap_or_else(|| "understudy.build".to_string());
    let chrome_theme = match spec.theme {
        ThemeMode::Dark => ChromeTheme::Dark,
        ThemeMode::Light => ChromeTheme::Light,
    };

    // Decode page PNG, HDRI (pre-downsampled to <=1024px wide with exact LOD bias), desk texture,
    // browser chrome SVG, and headless wgpu context concurrently across CPU cores.
    let (gpu, page_image, hdri, desk_image, chrome_image) = std::thread::scope(|s| {
        let page_h = s.spawn(|| -> Result<RgbaImage, CliError> {
            Ok(image::open(assets.page_path)?.to_rgba8())
        });
        let hdri_h = s.spawn(|| -> Result<HdriImage, CliError> {
            Ok(match assets.hdri_path {
                Some(p) => HdriImage::load_max_width(p, 1024)?,
                None => HdriImage::synthetic_studio(256, 128),
            })
        });
        let aux_h = s.spawn(|| -> Result<(Option<RgbaImage>, Option<RgbaImage>), CliError> {
            let desk = match assets.desk_path {
                Some(p) => Some(image::open(p)?.to_rgba8()),
                None => None,
            };
            let chrome = if need_chrome {
                Some(render_browser_chrome(&BrowserChromeSpec {
                    domain,
                    theme: chrome_theme,
                    ..Default::default()
                })?)
            } else {
                None
            };
            Ok((desk, chrome))
        });

        let gpu = GpuContext::new();
        let page = page_h
            .join()
            .map_err(|_| CliError::Usage("page decode thread panicked".to_string()))?;
        let hdri = hdri_h
            .join()
            .map_err(|_| CliError::Usage("hdri decode thread panicked".to_string()))?;
        let (desk, chrome) = aux_h
            .join()
            .map_err(|_| CliError::Usage("asset decode thread panicked".to_string()))??;

        Ok::<_, CliError>((gpu?, page?, hdri?, desk, chrome))
    })?;

    Ok(LensEngine::new_with_gpu(
        gpu,
        LensConfig {
            device: tl.device(),
            page_image,
            chrome_image,
            desk_image,
            hdri,
            width: assets.dims.0,
            height: assets.dims.1,
            page_height_pt: spec.page_height_pt,
            include_chrome: spec.include_chrome,
            render_chassis: assets.render_chassis,
            finish: assets.finish,
            theme: spec.theme,
            lid_tilt_rad: tl.lid_tilt_rad(),
            hdri_rot_rad: spec.hdri_rot_rad,
            hdri_exposure: spec.hdri_exposure,
            glare: spec.glare,
            screen_brightness: spec.screen_brightness,
            grain_strength: 0.026,
        },
    )?)
}

fn cmd_preview(
    shots_path: &Path,
    page_override: Option<PathBuf>,
    hdri_override: Option<PathBuf>,
    desk_override: Option<PathBuf>,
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

    let render_chassis = desk_override.is_some()
        || tl.spec().shots.iter().any(|s| !s.clamp_to_screen);
    let mut engine = build_engine(
        &tl,
        EngineAssets {
            page_path: &page_path,
            hdri_path: hdri_path.as_deref(),
            desk_path: desk_override.as_deref(),
            dims,
            render_chassis,
            finish: ChassisFinish::SpaceBlack,
        },
    )?;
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
            if !fill.passed && tl.spec().shots[span.index].clamp_to_screen {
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

struct RenderArgs {
    shots: PathBuf,
    page: Option<PathBuf>,
    hdri: Option<PathBuf>,
    desk_tex: Option<PathBuf>,
    out: Option<PathBuf>,
    web_out: Option<PathBuf>,
    encoder: CliEncoder,
    preset: CliPreset,
    crf: u8,
    raw: bool,
}

fn cmd_render(args: RenderArgs) -> Result<(), CliError> {
    if !args.raw && args.out.is_none() {
        return Err(CliError::Usage(
            "pass either --out <film.mp4> or --raw (streams RGB24 to stdout)".to_string(),
        ));
    }
    let t0 = Instant::now();
    let tl = load_timeline(&args.shots)?;
    let page_path = resolve_asset_path(
        args.page,
        tl.spec().page_image.as_deref(),
        &args.shots,
        "page",
    )?;
    let hdri_path = match args.hdri {
        Some(p) => Some(p),
        None => tl.spec().hdri_path.as_deref().map(|s| {
            let p = PathBuf::from(s);
            if p.is_absolute() {
                p
            } else {
                args.shots.parent().unwrap_or_else(|| Path::new(".")).join(p)
            }
        }),
    };

    let dims = (tl.spec().width, tl.spec().height);
    let render_chassis = args.desk_tex.is_some()
        || tl.spec().shots.iter().any(|s| !s.clamp_to_screen);
    let total = tl.total_frames();

    if args.raw {
        let mut engine = build_engine(
            &tl,
            EngineAssets {
                page_path: &page_path,
                hdri_path: hdri_path.as_deref(),
                desk_path: args.desk_tex.as_deref(),
                dims,
                render_chassis,
                finish: ChassisFinish::SpaceBlack,
            },
        )?;
        let mut rgb_scratch = Vec::with_capacity((dims.0 * dims.1 * 3) as usize);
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

    let mp4_path = args.out.expect("checked above");
    if let Some(parent) = mp4_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }

    // Spawn ffmpeg concurrently with asset decode + GPU init so VideoToolbox/x264 session setup
    // overlaps with PNG/HDRI decoding and shader upload.
    let can_pack_yuv = dims.0 >= 32 && dims.1 >= 32 && dims.0.is_multiple_of(8) && dims.1.is_multiple_of(2);
    let size_arg = format!("{}x{}", dims.0, dims.1);
    let fps_arg = tl.spec().fps.to_string();
    let crf_arg = args.crf.to_string();
    let vt_q = if args.crf <= 16 { "78" } else { "65" };
    let yuv_fmt = match args.encoder {
        CliEncoder::Videotoolbox => YuvFormat::Nv12,
        CliEncoder::X264 => YuvFormat::Planar420,
    };

    let mut ff_args = vec![
        "-y",
        "-f",
        "rawvideo",
        "-pix_fmt",
        if can_pack_yuv {
            yuv_fmt.ffmpeg_pix_fmt()
        } else {
            "rgb24"
        },
        "-s",
        &size_arg,
        "-r",
        &fps_arg,
    ];
    if can_pack_yuv {
        ff_args.extend_from_slice(&[
            "-color_range",
            "tv",
            "-colorspace",
            "bt709",
            "-color_primaries",
            "bt709",
            "-color_trc",
            "bt709",
            "-i",
            "-",
        ]);
    } else {
        ff_args.extend_from_slice(&[
            "-i",
            "-",
            "-vf",
            "scale=in_range=full:out_range=tv,format=yuv420p",
        ]);
    }
    match args.encoder {
        CliEncoder::X264 => {
            ff_args.extend_from_slice(&[
                "-c:v",
                "libx264",
                "-preset",
                args.preset.as_str(),
                "-crf",
                &crf_arg,
            ]);
        }
        CliEncoder::Videotoolbox => {
            ff_args.extend_from_slice(&["-c:v", "h264_videotoolbox", "-q:v", vt_q]);
        }
    }
    ff_args.extend_from_slice(&[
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
    ]);

    let mut ff = Command::new("ffmpeg")
        .args(&ff_args)
        .arg(&mp4_path)
        .stdin(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?;

    let mut engine = match build_engine(
        &tl,
        EngineAssets {
            page_path: &page_path,
            hdri_path: hdri_path.as_deref(),
            desk_path: args.desk_tex.as_deref(),
            dims,
            render_chassis,
            finish: ChassisFinish::SpaceBlack,
        },
    ) {
        Ok(e) => e,
        Err(err) => {
            let _ = ff.kill();
            let _ = ff.wait();
            return Err(err);
        }
    };

    if engine.can_pack_yuv() && can_pack_yuv {
        let stdin = ff.stdin.take().expect("piped stdin");
        let frame_len = (dims.0 * dims.1 * 3 / 2) as usize;
        let (tx_full, rx_full) = std::sync::mpsc::sync_channel::<Vec<u8>>(6);
        let (tx_free, rx_free) = std::sync::mpsc::sync_channel::<Vec<u8>>(6);
        for _ in 0..6 {
            let _ = tx_free.send(vec![0u8; frame_len]);
        }
        let writer_handle = std::thread::spawn(move || -> io::Result<()> {
            let mut writer = BufWriter::with_capacity(frame_len.min(4 * 1024 * 1024), stdin);
            while let Ok(buf) = rx_full.recv() {
                writer.write_all(&buf)?;
                let _ = tx_free.send(buf);
            }
            writer.flush()
        });

        let cameras: Vec<_> = (0..total)
            .map(|f| tl.frame(f))
            .collect::<Result<Vec<_>, _>>()?;
        engine.render_stream_yuv(cameras, yuv_fmt, |f, yuv_bytes| {
            let mut buf = rx_free
                .recv()
                .map_err(|e| LensError::Readback(format!("writer closed early: {e}")))?;
            buf.copy_from_slice(yuv_bytes);
            tx_full
                .send(buf)
                .map_err(|e| LensError::Readback(format!("writer send failed: {e}")))?;
            if (f + 1) % 60 == 0 || f + 1 == total {
                eprintln!(
                    "rendered {}/{total} frames ({:.2}s, {:.1} fps)",
                    f + 1,
                    t0.elapsed().as_secs_f32(),
                    (f + 1) as f32 / t0.elapsed().as_secs_f32().max(0.01)
                );
            }
            Ok(())
        })?;
        drop(tx_full);
        writer_handle
            .join()
            .map_err(|_| CliError::Usage("writer thread panicked".to_string()))??;
    } else {
        let mut rgb_scratch = Vec::with_capacity((dims.0 * dims.1 * 3) as usize);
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

    if let Some(web_path) = args.web_out {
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
