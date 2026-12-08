//! Composable CLI for capturing, framing, photographing, filming, and verifying software visuals.

#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "CLI binary writes user-facing output and progress to stdout and stderr"
)]

use std::fs::{self, File};
use std::io::{self, BufReader, BufWriter, Read as _, Write as _};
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
    CompanionConfig, Finish, GpuContext, HdriError, HdriImage, LensConfig, LensEngine, LensError,
    PipeConfig, PipeEngine, StageEngine, Tone, YuvFormat, write_rgb24,
};
use understudy_build_optics::{
    EasingKind, HandheldSpec, OpticsError, ParamCurve, PhotoRecipe, PhotoRecipeOptions, ShotList,
    ShotSpec, ThemeMode, Timeline,
};
use understudy_build_qc::{
    ContactSheetOptions, QcError, VideoQcConfig, build_contact_sheet, check_legibility,
    check_screen_fill, verify_video,
};
use understudy_build_stage::{
    Assets, DynamicMedia, MediaError, MediaKind, MediaOptions, MediaStream, MotionStream,
    MotionTrack, Overlay, Stage, StageError, Track, classify_media_path, list_sequence_frames,
    validate_override_surfaces,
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
    #[error("{0}")]
    Stage(#[from] StageError),
    #[error("{0}")]
    Media(#[from] MediaError),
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
            CliTheme::Dark => Self::Dark,
            CliTheme::Light => Self::Light,
        }
    }
}

impl From<CliTheme> for ChromeTheme {
    fn from(v: CliTheme) -> Self {
        match v {
            CliTheme::Dark => Self::Dark,
            CliTheme::Light => Self::Light,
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
            CliFit::Cover => Self::Cover,
            CliFit::Contain => Self::Contain,
        }
    }
}

#[derive(Clone, Copy, ValueEnum)]
enum CliTone {
    /// Colors pass through unchanged.
    Neutral,
    /// Soft highlight shoulder, warm tint and lifted black.
    Film,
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
    const fn as_str(self) -> &'static str {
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
            CliFinish::SpaceBlack => Self::SpaceBlack,
            CliFinish::Silver => Self::Silver,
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
            CliRecipe::StraightOn => Self::StraightOn,
            CliRecipe::LowCloseup => Self::LowCloseup,
            CliRecipe::TextMacro => Self::TextMacro,
            CliRecipe::EdgeMacro => Self::EdgeMacro,
            CliRecipe::SquareShallow => Self::SquareShallow,
            CliRecipe::DeskThreeQuarter => Self::DeskThreeQuarter,
            CliRecipe::FullDevice => Self::FullDevice,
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
        /// Timestamp in seconds when --page is a video clip or frame sequence.
        #[arg(long, default_value_t = 0.0)]
        page_time: f32,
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
        /// Optional companion device slug placed beside the primary device (e.g. iphone-18-pro).
        #[arg(long)]
        companion_device: Option<String>,
        /// Screen image/video/sequence for --companion-device.
        #[arg(long)]
        companion_page: Option<PathBuf>,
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
        /// Optional transparent RGBA PNG, frame sequence, or alpha video composited in sRGB after finish.
        #[arg(long)]
        overlay: Option<PathBuf>,
        /// Optional companion device slug placed beside the primary device (e.g. iphone-18-pro).
        #[arg(long)]
        companion_device: Option<String>,
        /// Screen image/video/sequence for --companion-device.
        #[arg(long)]
        companion_page: Option<PathBuf>,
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
    /// Render a stage (a set of flat surfaces filmed by an orbit camera): review frames with
    /// --at, or the whole film to an MP4 with --out.
    Stage {
        stage: PathBuf,
        /// Times in seconds to render as PNG review frames, e.g. --at 0,2.5,4
        #[arg(long, value_delimiter = ',', allow_hyphen_values = true)]
        at: Vec<f32>,
        /// Where review frames go (default: review/ next to the stage file).
        #[arg(long)]
        frames_dir: Option<PathBuf>,
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// An audio file to mux into the MP4 (encoded as AAC, trimmed to the picture).
        #[arg(long)]
        audio: Option<PathBuf>,
        /// Optional per-frame transform stream (NDJSON or JSON array file, or '-' for stdin).
        #[arg(long)]
        motion: Option<PathBuf>,
        /// Optional transparent RGBA PNG, frame sequence, or alpha video composited in sRGB after finish.
        #[arg(long)]
        overlay: Option<PathBuf>,
        /// Multiplies the stage's width, height and blur cap (2 renders a 1080p stage at 4K).
        #[arg(long, default_value_t = 1.0)]
        scale: f32,
        /// Surface SVGs rasterize at this multiple of their own size (times --scale).
        #[arg(long, default_value_t = 2.0)]
        svg_scale: f32,
        #[arg(long, default_value_t = 0.01)]
        grain: f32,
        /// How much the corners darken (0 = none).
        #[arg(long, default_value_t = 0.05)]
        vignette: f32,
        #[arg(long, value_enum, default_value_t = CliTone::Neutral)]
        tone: CliTone,
        #[arg(long, value_enum, default_value_t = CliEncoder::X264)]
        encoder: CliEncoder,
        #[arg(long, value_enum, default_value_t = CliPreset::Slow)]
        preset: CliPreset,
        #[arg(long, default_value_t = 14)]
        crf: u8,
    },
    /// Encode raw RGBA8 frames from stdin (or an image sequence / video) through GPU finish and
    /// BT.709 NV12/YUV420p hardware encoding.
    Pipe {
        /// Frame sequence directory/pattern or video clip; omit (or pass '-') to read raw RGBA8
        /// frames from stdin.
        #[arg(long)]
        input: Option<PathBuf>,
        /// Frame width in pixels (required when reading raw RGBA8 from stdin).
        #[arg(long)]
        width: Option<u32>,
        /// Frame height in pixels (required when reading raw RGBA8 from stdin).
        #[arg(long)]
        height: Option<u32>,
        #[arg(long, default_value_t = 30)]
        fps: u32,
        /// Optional transparent RGBA PNG, frame sequence, or alpha video composited in sRGB after finish.
        #[arg(long)]
        overlay: Option<PathBuf>,
        /// Optional audio file to mux into the MP4 (encoded as AAC, trimmed to the picture).
        #[arg(long)]
        audio: Option<PathBuf>,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long)]
        web_out: Option<PathBuf>,
        #[arg(long, default_value_t = 0.0)]
        grain: f32,
        #[arg(long, default_value_t = 0.0)]
        vignette: f32,
        #[arg(long, default_value_t = 0.0)]
        halation: f32,
        #[arg(long)]
        chromatic_aberration: bool,
        #[arg(long, value_enum, default_value_t = CliTone::Neutral)]
        tone: CliTone,
        #[arg(long, value_enum, default_value_t = CliEncoder::X264)]
        encoder: CliEncoder,
        #[arg(long, value_enum, default_value_t = CliPreset::Slow)]
        preset: CliPreset,
        #[arg(long, default_value_t = 14)]
        crf: u8,
        /// Run studio QC verification on the output MP4 immediately after encoding.
        #[arg(long)]
        qc: bool,
    },
    /// Verify an encoded MP4 with ffprobe, signalstats, tblend, and optional contact sheet.
    Qc {
        video: PathBuf,
        #[arg(long)]
        shots: Option<PathBuf>,
        #[arg(long)]
        stage: Option<PathBuf>,
        #[arg(long)]
        expected_frames: Option<u32>,
        #[arg(long)]
        expected_fps: Option<u32>,
        #[arg(long)]
        contact_sheet: Option<PathBuf>,
    },
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("error: {err}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "top-level CLI subcommand argument dispatch"
)]
fn run() -> Result<(), CliError> {
    let cli = Cli::parse();
    match cli.command {
        Commands::Devices => {
            cmd_devices();
            Ok(())
        }
        Commands::Frame {
            device,
            input,
            out,
            svg,
            padding,
            scale,
            fit,
            bg,
        } => cmd_frame(
            &device,
            input.as_deref(),
            &out,
            svg,
            padding,
            scale,
            fit,
            bg,
        ),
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
            page_time,
            page_height_pt,
            hdri_rot,
            domain,
            theme,
            no_chrome,
            align_top,
            unclamped,
            companion_device,
            companion_page,
        } => cmd_photo(&PhotoArgs {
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
            page_time,
            page_height_pt,
            hdri_rot,
            domain,
            theme,
            no_chrome,
            align_top,
            unclamped,
            companion_device,
            companion_page,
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
        } => cmd_preview(
            &shots,
            page,
            hdri,
            desk_tex.as_deref(),
            &out,
            frames_dir.as_deref(),
            (width, height),
        ),
        Commands::Render {
            shots,
            page,
            hdri,
            desk_tex,
            overlay,
            companion_device,
            companion_page,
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
            overlay,
            companion_device,
            companion_page,
            out,
            web_out,
            encoder,
            preset,
            crf,
            raw,
        }),
        Commands::Stage {
            stage,
            at,
            frames_dir,
            out,
            audio,
            motion,
            overlay,
            scale,
            svg_scale,
            grain,
            vignette,
            tone,
            encoder,
            preset,
            crf,
        } => cmd_stage(&StageArgs {
            stage,
            at,
            frames_dir,
            out,
            audio,
            motion,
            overlay,
            scale,
            svg_scale,
            finish: Finish {
                grain_strength: grain,
                halation: 0.0,
                vignette,
                tone: match tone {
                    CliTone::Neutral => Tone::Neutral,
                    CliTone::Film => Tone::Film,
                },
            },
            encode: Encode {
                encoder,
                preset,
                crf,
            },
        }),
        Commands::Pipe {
            input,
            width,
            height,
            fps,
            overlay,
            audio,
            out,
            web_out,
            grain,
            vignette,
            halation,
            chromatic_aberration,
            tone,
            encoder,
            preset,
            crf,
            qc,
        } => cmd_pipe(&PipeArgs {
            input,
            width,
            height,
            fps,
            overlay,
            audio,
            out,
            web_out,
            finish: Finish {
                grain_strength: grain,
                halation,
                vignette,
                tone: match tone {
                    CliTone::Neutral => Tone::Neutral,
                    CliTone::Film => Tone::Film,
                },
            },
            chromatic_aberration,
            encode: Encode {
                encoder,
                preset,
                crf,
            },
            qc,
        }),
        Commands::Qc {
            video,
            shots,
            stage,
            expected_frames,
            expected_fps,
            contact_sheet,
        } => cmd_qc(
            &video,
            shots.as_deref(),
            stage.as_deref(),
            expected_frames,
            expected_fps,
            contact_sheet,
        ),
    }
}

fn cmd_devices() {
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
}

#[expect(
    clippy::too_many_arguments,
    reason = "mirrors clap Frame subcommand flags directly"
)]
fn cmd_frame(
    device: &str,
    input: Option<&Path>,
    out: &Path,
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
            background: bg.unwrap_or_else(|| "#f4f4f5".to_owned()),
            ..Default::default()
        };
        fs::write(out, spec.to_svg(&opts))?;
        println!("wrote SVG frame {}", out.display());
        return Ok(());
    }
    let content = match input {
        Some(p) => Some(image::open(p)?.to_rgba8()),
        None => None,
    };
    let opts = DeviceFrameOptions {
        scale,
        padding_pt: padding,
        transparent_bg: bg.is_none(),
        background: bg.unwrap_or_else(|| "#f4f4f5".to_owned()),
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
    println!(
        "stitched {}x{} -> {}",
        img.width(),
        img.height(),
        out.display()
    );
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
    page_time: f32,
    page_height_pt: f32,
    hdri_rot: Option<f32>,
    domain: Option<String>,
    theme: CliTheme,
    no_chrome: bool,
    align_top: bool,
    unclamped: bool,
    companion_device: Option<String>,
    companion_page: Option<PathBuf>,
}

#[expect(
    clippy::too_many_lines,
    reason = "applies optional CLI camera overrides on top of photo recipe defaults and renders one frame"
)]
fn cmd_photo(args: &PhotoArgs) -> Result<(), CliError> {
    let device_id = args.device.parse::<DeviceId>()?;
    let theme: ThemeMode = args.theme.into();
    let mut list = args.recipe.map_or_else(
        || ShotList {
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
            page_fps: None,
            page_loop: false,
            page_start_sec: 0.0,
            hdri_path: None,
            companion: None,
            shots: vec![ShotSpec {
                name: "photo".to_owned(),
                move_label: "Still".to_owned(),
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
                pointer: None,
                spotlight: None,
            }],
        },
        |recipe| {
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
        },
    );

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
        || args.dist_h.is_some()
        || args.companion_device.is_some();

    let tl = Timeline::build(list)?;
    let (mut engine, page_media) = build_engine(
        &tl,
        &EngineAssets {
            page_path: &args.page,
            hdri_path: args.hdri.as_deref(),
            desk_path: args.desk_tex.as_deref(),
            dims: (args.width, args.height),
            render_chassis,
            finish: args.finish.into(),
        },
    )?;
    if let Some(comp_slug) = &args.companion_device {
        let comp_dev = comp_slug.parse::<DeviceId>()?.spec();
        let comp_path = args.companion_page.as_deref().unwrap_or(&args.page);
        let comp_img = load_still_or_frame(comp_path, args.page_time, 30.0)?;
        engine.set_companion(&CompanionConfig {
            device: comp_dev,
            page_image: comp_img,
            offset_m: None,
            yaw_rad: (-16.0_f32).to_radians(),
            tilt_rad: 8.0_f32.to_radians(),
        });
    }
    if let Some(media) = &page_media
        && args.page_time > 0.0
    {
        let frame_img = media.frame_at(args.page_time)?;
        engine.update_page_image(&frame_img)?;
    }
    let cam = tl.frame(0)?;
    let img = engine.render_image(&cam)?;
    if let Some(parent) = args.out.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    img.save(&args.out)?;
    let leg = check_legibility(&img, theme);
    if render_chassis {
        println!(
            "rendered {}x{} 3D photo -> {} (dist={:.3}m, focus={:.3}m, legibility: {})",
            img.width(),
            img.height(),
            args.out.display(),
            cam.dist_m,
            cam.focus_dist_m,
            leg.note
        );
    } else {
        let fill = check_screen_fill(&img, 0.02);
        println!(
            "rendered {}x{} photo -> {} (fill: {}, legibility: {})",
            img.width(),
            img.height(),
            args.out.display(),
            fill.note,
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
        return Ok(shots_path
            .parent()
            .unwrap_or_else(|| Path::new("."))
            .join(p));
    }
    Err(CliError::Usage(format!(
        "missing {flag_name}: pass --{flag_name} or set it in shots.json"
    )))
}

fn build_engine(
    tl: &Timeline,
    assets: &EngineAssets<'_>,
) -> Result<(LensEngine, Option<DynamicMedia>), CliError> {
    let spec = tl.spec();
    let need_chrome = spec.include_chrome && tl.device().browser_chrome_pt.is_some();
    let domain = spec
        .domain
        .clone()
        .unwrap_or_else(|| "understudy.build".to_owned());
    let chrome_theme = match spec.theme {
        ThemeMode::Dark => ChromeTheme::Dark,
        ThemeMode::Light => ChromeTheme::Light,
    };
    let page_opts = MediaOptions {
        fps: spec.page_fps,
        looping: spec.page_loop,
        start_sec: spec.page_start_sec,
    };
    let timeline_fps = spec.fps as f32;

    // Decode page media (static image, video clip, or frame sequence), HDRI, desk texture,
    // browser chrome SVG, and headless wgpu context concurrently across CPU cores.
    let (gpu, (page_image, page_media), hdri, desk_image, chrome_image) =
        std::thread::scope(|s| {
            let page_h = s.spawn(|| -> Result<(RgbaImage, Option<DynamicMedia>), CliError> {
                match classify_media_path(assets.page_path) {
                    MediaKind::Static => Ok((image::open(assets.page_path)?.to_rgba8(), None)),
                    MediaKind::Video | MediaKind::Sequence => {
                        let media = DynamicMedia::open(assets.page_path, page_opts, timeline_fps)?;
                        let first = media.frame_at(0.0)?;
                        Ok((first, Some(media)))
                    }
                }
            });
            let hdri_h = s.spawn(|| -> Result<HdriImage, CliError> {
                Ok(match assets.hdri_path {
                    Some(p) => HdriImage::load_max_width(p, 1024)?,
                    None => HdriImage::synthetic_studio(256, 128),
                })
            });
            let aux_h = s.spawn(
                || -> Result<(Option<RgbaImage>, Option<RgbaImage>), CliError> {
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
                },
            );

            let gpu = GpuContext::new();
            let page = page_h.join().map_err(|panic| {
                CliError::Usage(format!("page decode thread panicked: {panic:?}"))
            })?;
            let hdri = hdri_h.join().map_err(|panic| {
                CliError::Usage(format!("hdri decode thread panicked: {panic:?}"))
            })?;
            let (desk, chrome) = aux_h.join().map_err(|panic| {
                CliError::Usage(format!("asset decode thread panicked: {panic:?}"))
            })??;

            Ok::<_, CliError>((gpu?, page?, hdri?, desk, chrome))
        })?;

    let engine = LensEngine::new_with_gpu(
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
    )?;
    Ok((engine, page_media))
}

fn cmd_preview(
    shots_path: &Path,
    page_override: Option<PathBuf>,
    hdri_override: Option<PathBuf>,
    desk_override: Option<&Path>,
    out_sheet: &Path,
    frames_dir: Option<&Path>,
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
    let hdri_path = hdri_override.or_else(|| {
        tl.spec().hdri_path.as_deref().map(|s| {
            let p = PathBuf::from(s);
            if p.is_absolute() {
                p
            } else {
                shots_path
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join(p)
            }
        })
    });

    let render_chassis =
        desk_override.is_some() || tl.spec().shots.iter().any(|s| !s.clamp_to_screen);
    let (mut engine, page_media) = build_engine(
        &tl,
        &EngineAssets {
            page_path: &page_path,
            hdri_path: hdri_path.as_deref(),
            desk_path: desk_override,
            dims,
            render_chassis,
            finish: ChassisFinish::SpaceBlack,
        },
    )?;
    if let Some(dir) = &frames_dir {
        fs::create_dir_all(dir)?;
    }

    let mut preview_frames: Vec<RgbaImage> = Vec::with_capacity(tl.spans().len() * 2);
    let mut fill_failures = 0_usize;
    let fps = tl.spec().fps as f32;

    for span in tl.spans() {
        let start_f = span.start_frame;
        let end_f = span.start_frame + span.frame_count - 1;
        for (label, fi) in [("start", start_f), ("end", end_f)] {
            if let Some(media) = &page_media {
                let frame_img = media.frame_at(fi as f32 / fps)?;
                engine.update_page_image(&frame_img)?;
            }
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
    overlay: Option<PathBuf>,
    companion_device: Option<String>,
    companion_page: Option<PathBuf>,
    out: Option<PathBuf>,
    web_out: Option<PathBuf>,
    encoder: CliEncoder,
    preset: CliPreset,
    crf: u8,
    raw: bool,
}

fn load_still_or_frame(
    path: &Path,
    time_sec: f32,
    default_fps: f32,
) -> Result<RgbaImage, CliError> {
    match classify_media_path(path) {
        MediaKind::Static => Ok(image::open(path)?.to_rgba8()),
        MediaKind::Video | MediaKind::Sequence => {
            let media = DynamicMedia::open(path, MediaOptions::default(), default_fps)?;
            Ok(media.frame_at(time_sec)?)
        }
    }
}

fn attach_companion_for_timeline(
    engine: &mut LensEngine,
    tl: &Timeline,
    shots_path: &Path,
    default_page: &Path,
    cli_device: Option<&str>,
    cli_page: Option<&Path>,
) -> Result<(), CliError> {
    let spec_comp = tl.spec().companion.as_ref();
    let device = match (cli_device, spec_comp) {
        (Some(slug), _) => slug.parse::<DeviceId>()?.spec(),
        (None, Some(c)) => c.device.spec(),
        (None, None) => return Ok(()),
    };
    let page_path = cli_page.map_or_else(
        || {
            spec_comp.and_then(|c| c.page_image.as_deref()).map_or_else(
                || default_page.to_path_buf(),
                |s| {
                    let p = PathBuf::from(s);
                    if p.is_absolute() {
                        p
                    } else {
                        shots_path
                            .parent()
                            .unwrap_or_else(|| Path::new("."))
                            .join(p)
                    }
                },
            )
        },
        Path::to_path_buf,
    );
    let page_image = load_still_or_frame(&page_path, 0.0, tl.spec().fps as f32)?;
    engine.set_companion(&CompanionConfig {
        device,
        page_image,
        offset_m: spec_comp.and_then(|c| c.offset_m),
        yaw_rad: spec_comp.map_or(-16.0_f32, |c| c.yaw_deg).to_radians(),
        tilt_rad: spec_comp.map_or(8.0_f32, |c| c.tilt_deg).to_radians(),
    });
    Ok(())
}

struct OverlayFrame<'a> {
    rgba: &'a [u8],
    dims: (u32, u32),
}

enum OverlayFeed {
    Static { img: RgbaImage, uploaded: bool },
    Dynamic { stream: MediaStream },
}

impl OverlayFeed {
    fn open(path: &Path, fps: f32) -> Result<Self, CliError> {
        match classify_media_path(path) {
            MediaKind::Static => Ok(Self::Static {
                img: image::open(path)?.to_rgba8(),
                uploaded: false,
            }),
            MediaKind::Video | MediaKind::Sequence => {
                let media = DynamicMedia::open(path, MediaOptions::default(), fps)?;
                let stream = media.open_stream(fps)?;
                Ok(Self::Dynamic { stream })
            }
        }
    }

    fn next_frame(&mut self, time_sec: f32) -> Result<Option<OverlayFrame<'_>>, MediaError> {
        match self {
            Self::Static { img, uploaded } => {
                if *uploaded {
                    Ok(None)
                } else {
                    *uploaded = true;
                    Ok(Some(OverlayFrame {
                        rgba: img.as_raw().as_slice(),
                        dims: img.dimensions(),
                    }))
                }
            }
            Self::Dynamic { stream } => {
                let dims = stream.dimensions();
                Ok(stream
                    .frame_for_time(time_sec)?
                    .map(|rgba| OverlayFrame { rgba, dims }))
            }
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "orchestrates concurrent ffmpeg spawn, GPU engine init, pipelined YUV/RGB streaming, and optional web transcode"
)]
fn cmd_render(args: RenderArgs) -> Result<(), CliError> {
    if !args.raw && args.out.is_none() {
        return Err(CliError::Usage(
            "pass either --out <film.mp4> or --raw (streams RGB24 to stdout)".to_owned(),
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
    let hdri_path = args.hdri.or_else(|| {
        tl.spec().hdri_path.as_deref().map(|s| {
            let p = PathBuf::from(s);
            if p.is_absolute() {
                p
            } else {
                args.shots
                    .parent()
                    .unwrap_or_else(|| Path::new("."))
                    .join(p)
            }
        })
    });

    let dims = (tl.spec().width, tl.spec().height);
    let render_chassis = args.desk_tex.is_some()
        || args.companion_device.is_some()
        || tl.spec().companion.is_some()
        || tl.spec().shots.iter().any(|s| !s.clamp_to_screen);
    let total = tl.total_frames();

    let fps = tl.spec().fps as f32;
    let mut overlay_feed = args
        .overlay
        .as_deref()
        .map(|p| OverlayFeed::open(p, fps))
        .transpose()?;
    if args.raw {
        let (mut engine, page_media) = build_engine(
            &tl,
            &EngineAssets {
                page_path: &page_path,
                hdri_path: hdri_path.as_deref(),
                desk_path: args.desk_tex.as_deref(),
                dims,
                render_chassis,
                finish: ChassisFinish::SpaceBlack,
            },
        )?;
        if overlay_feed.is_some() {
            engine.enable_overlay();
        }
        attach_companion_for_timeline(
            &mut engine,
            &tl,
            &args.shots,
            &page_path,
            args.companion_device.as_deref(),
            args.companion_page.as_deref(),
        )?;
        let mut page_stream = page_media
            .as_ref()
            .map(|m| m.open_stream(fps))
            .transpose()?;
        let mut rgb_scratch = Vec::with_capacity((dims.0 * dims.1 * 3) as usize);
        let stdout = io::stdout();
        let mut writer = BufWriter::new(stdout.lock());
        for f in 0..total {
            let t = f as f32 / fps;
            if let Some(stream) = &mut page_stream
                && let Some(rgba) = stream.frame_for_time(t)?
            {
                engine.update_page_rgba(rgba)?;
            }
            if let Some(ov) = &mut overlay_feed
                && let Some(frame) = ov.next_frame(t)?
            {
                engine.update_overlay_rgba(frame.rgba, frame.dims)?;
            }
            let cam = tl.frame(f)?;
            let rgba = engine.render_rgba(&cam)?;
            write_rgb24(&rgba, &mut rgb_scratch, &mut writer)?;
        }
        writer.flush()?;
        return Ok(());
    }

    let mp4_path = args.out.ok_or_else(|| {
        CliError::Usage(
            "pass either --out <film.mp4> or --raw (streams RGB24 to stdout)".to_owned(),
        )
    })?;

    // Spawn ffmpeg concurrently with asset decode + GPU init so VideoToolbox/x264 session setup
    // overlaps with PNG/HDRI decoding and shader upload.
    let can_pack_yuv =
        dims.0 >= 32 && dims.1 >= 32 && dims.0.is_multiple_of(8) && dims.1.is_multiple_of(2);
    let encode = Encode {
        encoder: args.encoder,
        preset: args.preset,
        crf: args.crf,
    };
    let yuv_fmt = encode.yuv_format();
    let mut ff = spawn_ffmpeg(&mp4_path, dims, tl.spec().fps, encode, can_pack_yuv, None)?;

    let (mut engine, page_media) = match build_engine(
        &tl,
        &EngineAssets {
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
            drop(ff.kill());
            drop(ff.wait());
            return Err(err);
        }
    };

    if overlay_feed.is_some() {
        engine.enable_overlay();
    }
    attach_companion_for_timeline(
        &mut engine,
        &tl,
        &args.shots,
        &page_path,
        args.companion_device.as_deref(),
        args.companion_page.as_deref(),
    )?;

    let mut page_stream = page_media
        .as_ref()
        .map(|m| m.open_stream(fps))
        .transpose()?;

    if engine.can_pack_yuv() && can_pack_yuv {
        let cameras: Vec<_> = (0..total)
            .map(|f| tl.frame(f))
            .collect::<Result<Vec<_>, _>>()?;
        pipe_yuv(&mut ff, dims, total, t0, |on_frame| {
            engine.render_stream_yuv_with(
                cameras,
                yuv_fmt,
                |updater, cam| {
                    let t = cam.frame_index as f32 / fps;
                    if let Some(stream) = &mut page_stream
                        && let Some(rgba) = stream
                            .frame_for_time(t)
                            .map_err(|e| LensError::TextureUpdate(e.to_string()))?
                    {
                        updater.update_rgba(rgba)?;
                    }
                    if let Some(ov) = &mut overlay_feed
                        && let Some(frame) = ov
                            .next_frame(t)
                            .map_err(|e| LensError::TextureUpdate(e.to_string()))?
                    {
                        updater.update_overlay_rgba(frame.rgba, frame.dims)?;
                    }
                    Ok(cam.clone())
                },
                on_frame,
            )
        })?;
    } else {
        let mut rgb_scratch = Vec::with_capacity((dims.0 * dims.1 * 3) as usize);
        let stdin = ff
            .stdin
            .take()
            .ok_or_else(|| CliError::Usage("ffmpeg stdin pipe unavailable".to_owned()))?;
        let mut writer = BufWriter::new(stdin);
        for f in 0..total {
            let t = f as f32 / fps;
            if let Some(stream) = &mut page_stream
                && let Some(rgba) = stream.frame_for_time(t)?
            {
                engine.update_page_rgba(rgba)?;
            }
            if let Some(ov) = &mut overlay_feed
                && let Some(frame) = ov.next_frame(t)?
            {
                engine.update_overlay_rgba(frame.rgba, frame.dims)?;
            }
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
        transcode_web_mp4(&mp4_path, &web_path)?;
        println!("wrote web copy -> {}", web_path.display());
    }

    println!(
        "rendered {total} frames in {:.2}s -> {}",
        t0.elapsed().as_secs_f32(),
        mp4_path.display()
    );
    Ok(())
}

#[derive(Clone, Copy)]
struct Encode {
    encoder: CliEncoder,
    preset: CliPreset,
    crf: u8,
}

impl Encode {
    const fn yuv_format(self) -> YuvFormat {
        match self.encoder {
            CliEncoder::Videotoolbox => YuvFormat::Nv12,
            CliEncoder::X264 => YuvFormat::Planar420,
        }
    }
}

/// Starts ffmpeg reading raw frames on stdin: GPU-packed YUV when `yuv_input`, else RGB24.
/// `audio` is muxed in as AAC and trimmed to the picture.
fn spawn_ffmpeg(
    mp4_path: &Path,
    dims: (u32, u32),
    fps: u32,
    encode: Encode,
    yuv_input: bool,
    audio: Option<&Path>,
) -> Result<std::process::Child, CliError> {
    if let Some(parent) = mp4_path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let size_arg = format!("{}x{}", dims.0, dims.1);
    let fps_arg = fps.to_string();
    let crf_arg = encode.crf.to_string();
    let vt_q = if encode.crf <= 16 { "78" } else { "65" };

    let mut ff_args = vec![
        "-y",
        "-f",
        "rawvideo",
        "-pix_fmt",
        if yuv_input {
            encode.yuv_format().ffmpeg_pix_fmt()
        } else {
            "rgb24"
        },
        "-s",
        &size_arg,
        "-r",
        &fps_arg,
    ];
    if yuv_input {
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
    let audio_arg = audio.map(|a| a.to_string_lossy().into_owned());
    if let Some(audio_path) = &audio_arg {
        ff_args.extend_from_slice(&[
            "-i",
            audio_path,
            "-map",
            "0:v",
            "-map",
            "1:a",
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-shortest",
        ]);
    }
    match encode.encoder {
        CliEncoder::X264 => {
            ff_args.extend_from_slice(&[
                "-c:v",
                "libx264",
                "-preset",
                encode.preset.as_str(),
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

    Ok(Command::new("ffmpeg")
        .args(&ff_args)
        .arg(mp4_path)
        .stdin(Stdio::piped())
        .stderr(Stdio::inherit())
        .spawn()?)
}

/// Feeds GPU-packed YUV frames to ffmpeg's stdin from a writer thread, so encoding overlaps
/// rendering. `render` streams frames into the callback it is handed.
fn pipe_yuv<R>(
    ff: &mut std::process::Child,
    dims: (u32, u32),
    total: u32,
    t0: Instant,
    render: R,
) -> Result<(), CliError>
where
    R: FnOnce(&mut dyn FnMut(u32, &[u8]) -> Result<(), LensError>) -> Result<(), LensError>,
{
    let stdin = ff
        .stdin
        .take()
        .ok_or_else(|| CliError::Usage("ffmpeg stdin pipe unavailable".to_owned()))?;
    let frame_len = (dims.0 * dims.1 * 3 / 2) as usize;
    let (tx_full, rx_full) = std::sync::mpsc::sync_channel::<Vec<u8>>(6);
    let (tx_free, rx_free) = std::sync::mpsc::sync_channel::<Vec<u8>>(6);
    for _ in 0..6 {
        drop(tx_free.send(vec![0_u8; frame_len]));
    }
    let writer_handle = std::thread::spawn(move || -> io::Result<()> {
        let mut writer = BufWriter::with_capacity(frame_len.min(4 * 1024 * 1024), stdin);
        while let Ok(buf) = rx_full.recv() {
            writer.write_all(&buf)?;
            drop(tx_free.send(buf));
        }
        writer.flush()
    });

    render(&mut |f, yuv_bytes| {
        let mut buf = rx_free
            .recv()
            .map_err(|e| LensError::Readback(format!("writer closed early: {e}")))?;
        buf.copy_from_slice(yuv_bytes);
        tx_full
            .send(buf)
            .map_err(|e| LensError::Readback(format!("writer send failed: {e}")))?;
        if (f + 1).is_multiple_of(60) || (total > 0 && f + 1 == total) {
            let elapsed = t0.elapsed().as_secs_f32();
            let fps_now = (f + 1) as f32 / elapsed.max(0.01);
            if total > 0 {
                eprintln!(
                    "rendered {}/{total} frames ({elapsed:.2}s, {fps_now:.1} fps)",
                    f + 1
                );
            } else {
                eprintln!(
                    "rendered {} frames ({elapsed:.2}s, {fps_now:.1} fps)",
                    f + 1
                );
            }
        }
        Ok(())
    })?;
    drop(tx_full);
    writer_handle
        .join()
        .map_err(|panic| CliError::Usage(format!("writer thread panicked: {panic:?}")))??;
    Ok(())
}

struct StageArgs {
    stage: PathBuf,
    at: Vec<f32>,
    frames_dir: Option<PathBuf>,
    out: Option<PathBuf>,
    audio: Option<PathBuf>,
    motion: Option<PathBuf>,
    overlay: Option<PathBuf>,
    scale: f32,
    svg_scale: f32,
    finish: Finish,
    encode: Encode,
}

fn cmd_stage(args: &StageArgs) -> Result<(), CliError> {
    if args.at.is_empty() && args.out.is_none() {
        return Err(CliError::Usage(
            "pass --at <t,...> for review frames or --out <film.mp4>".to_owned(),
        ));
    }
    let t0 = Instant::now();
    let mut stage = Stage::load(&args.stage)?;
    append_cli_overlay(&mut stage, args.overlay.as_deref())?;
    stage.scale(args.scale);
    stage.validate()?;
    let dims = (stage.width, stage.height);
    let base = args.stage.parent().unwrap_or_else(|| Path::new("."));

    let mp4 = match &args.out {
        Some(path) => {
            let yuv = dims.0.is_multiple_of(8) && dims.1.is_multiple_of(2);
            if !yuv {
                return Err(CliError::Usage(format!(
                    "MP4 output needs a width divisible by 8 and an even height (got {}x{})",
                    dims.0, dims.1
                )));
            }
            Some((
                path,
                spawn_ffmpeg(
                    path,
                    dims,
                    stage.fps,
                    args.encode,
                    true,
                    args.audio.as_deref(),
                )?,
            ))
        }
        None => None,
    };

    let gpu = std::thread::spawn(GpuContext::new);
    let assets = stage.prepare(base, args.svg_scale * args.scale)?;
    let gpu = gpu
        .join()
        .map_err(|panic| CliError::Usage(format!("GPU init thread panicked: {panic:?}")))??;
    let mut engine = StageEngine::new(gpu, &stage, &assets, args.finish)?;
    eprintln!(
        "loaded {} images and the GPU in {:.2}s",
        assets.images.len(),
        t0.elapsed().as_secs_f32()
    );

    let preloaded_motion = if args.at.is_empty() {
        None
    } else {
        load_motion_track(args.motion.as_deref(), &stage)?
    };

    if !args.at.is_empty() {
        let dir = args
            .frames_dir
            .clone()
            .unwrap_or_else(|| base.join("review"));
        render_stage_review_frames(
            &stage,
            &assets,
            &mut engine,
            &args.at,
            &dir,
            preloaded_motion.as_ref(),
        )?;
    }

    if let Some((path, mut ff)) = mp4 {
        render_stage_mp4(
            &stage,
            &assets,
            &mut engine,
            &mut ff,
            args.encode,
            preloaded_motion.as_ref(),
            if preloaded_motion.is_none() {
                args.motion.as_deref()
            } else {
                None
            },
            t0,
        )?;
        let status = ff.wait()?;
        if !status.success() {
            return Err(CliError::Usage(format!("ffmpeg exited with {status}")));
        }
        println!(
            "rendered {} frames in {:.2}s -> {}",
            stage.total_frames(),
            t0.elapsed().as_secs_f32(),
            path.display()
        );
    }
    Ok(())
}

fn append_cli_overlay(stage: &mut Stage, overlay: Option<&Path>) -> Result<(), CliError> {
    let Some(ov_path) = overlay else {
        return Ok(());
    };
    let resolved = if ov_path.is_absolute() {
        ov_path.to_path_buf()
    } else {
        std::env::current_dir()?.join(ov_path)
    };
    stage.overlay.push(Overlay::Layer {
        src: resolved,
        rect: None,
        from: 0.0,
        until: None,
        fps: None,
        looping: false,
        start_sec: 0.0,
        opacity: Track::Const(1.0),
    });
    Ok(())
}

fn render_stage_review_frames(
    stage: &Stage,
    assets: &Assets,
    engine: &mut StageEngine,
    times: &[f32],
    dir: &Path,
    motion: Option<&MotionTrack>,
) -> Result<(), CliError> {
    fs::create_dir_all(dir)?;
    for &t in times {
        if assets.has_dynamic_media() {
            for (img_idx, img) in assets.sample_dynamic_at(t)? {
                engine.update_image(img_idx, &img)?;
            }
        }
        let index = (t * stage.fps as f32).round() as u32;
        let ov = motion.and_then(|m| m.for_frame(index));
        let img = engine.render_image(&stage.frame_with_override(index, assets, ov))?;
        let path = dir.join(format!("t{t}.png"));
        img.save(&path)?;
        println!("{}", path.display());
    }
    Ok(())
}

fn load_motion_track(path: Option<&Path>, stage: &Stage) -> Result<Option<MotionTrack>, CliError> {
    let Some(p) = path else {
        return Ok(None);
    };
    let track = if p.as_os_str() == "-" {
        MotionTrack::from_reader(io::stdin().lock())?
    } else {
        MotionTrack::load(p)?
    };
    track.validate_for_stage(stage)?;
    Ok(Some(track))
}

#[expect(
    clippy::too_many_arguments,
    reason = "orchestrates stage MP4 streaming with optional dynamic media and per-frame motion overrides"
)]
fn render_stage_mp4(
    stage: &Stage,
    assets: &Assets,
    engine: &mut StageEngine,
    ff: &mut std::process::Child,
    encode: Encode,
    preloaded_motion: Option<&MotionTrack>,
    motion_path: Option<&Path>,
    t0: Instant,
) -> Result<(), CliError> {
    enum LiveMotion<'a> {
        None,
        Preloaded(&'a MotionTrack),
        Stdin(MotionStream<io::StdinLock<'a>>),
        File(MotionStream<BufReader<File>>),
    }

    let dims = (stage.width, stage.height);
    let total = stage.total_frames();
    let format = encode.yuv_format();
    let fps = stage.fps as f32;

    let mut dynamic = if assets.has_dynamic_media() {
        Some(assets.open_dynamic_streams(fps)?)
    } else {
        None
    };

    let stdin = io::stdin();
    let mut motion = match (preloaded_motion, motion_path) {
        (Some(track), _) => LiveMotion::Preloaded(track),
        (None, Some(p)) if p.as_os_str() == "-" => {
            LiveMotion::Stdin(MotionStream::new(stdin.lock())?)
        }
        (None, Some(p)) => LiveMotion::File(MotionStream::new(BufReader::new(File::open(p)?))?),
        (None, None) => LiveMotion::None,
    };

    pipe_yuv(ff, dims, total, t0, |on_frame| {
        engine.render_stream_yuv_with(
            0..total,
            format,
            |updater, &i| {
                if let Some(dyn_media) = &mut dynamic {
                    let t = i as f32 / fps;
                    dyn_media
                        .for_each_update(t, |idx, rgba| {
                            updater
                                .update_rgba(idx, rgba)
                                .map_err(|e| MediaError::ToolFailed {
                                    tool: "gpu",
                                    message: e.to_string(),
                                })
                        })
                        .map_err(|e| LensError::TextureUpdate(e.to_string()))?;
                }
                let owned_ov = match &mut motion {
                    LiveMotion::None | LiveMotion::Preloaded(_) => None,
                    LiveMotion::Stdin(stream) => stream
                        .take_frame(i)
                        .map_err(|e| LensError::TextureUpdate(e.to_string()))?,
                    LiveMotion::File(stream) => stream
                        .take_frame(i)
                        .map_err(|e| LensError::TextureUpdate(e.to_string()))?,
                };
                if let Some(ov) = &owned_ov {
                    validate_override_surfaces(ov, stage)
                        .map_err(|e| LensError::TextureUpdate(e.to_string()))?;
                }
                let ov_ref = match (&motion, &owned_ov) {
                    (LiveMotion::Preloaded(track), _) => track.for_frame(i),
                    (_, Some(ov)) => Some(ov),
                    _ => None,
                };
                Ok(stage.frame_with_override(i, assets, ov_ref))
            },
            on_frame,
        )
    })
}

fn transcode_web_mp4(mp4_path: &Path, web_path: &Path) -> Result<(), CliError> {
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
        .arg(web_path)
        .status()?;
    if !web_status.success() {
        return Err(CliError::Usage(format!(
            "ffmpeg web encode exited with {web_status}"
        )));
    }
    Ok(())
}

struct PipeArgs {
    input: Option<PathBuf>,
    width: Option<u32>,
    height: Option<u32>,
    fps: u32,
    overlay: Option<PathBuf>,
    audio: Option<PathBuf>,
    out: PathBuf,
    web_out: Option<PathBuf>,
    finish: Finish,
    chromatic_aberration: bool,
    encode: Encode,
    qc: bool,
}

enum PipeFrameIter<'a> {
    Stdin {
        reader: BufReader<io::StdinLock<'a>>,
        frame_bytes: usize,
    },
    Sequence {
        paths: Vec<PathBuf>,
        next: usize,
        dims: (u32, u32),
    },
    Video {
        stream: MediaStream,
        fps: f32,
        next: u32,
        dims: (u32, u32),
    },
}

impl PipeFrameIter<'_> {
    fn next_rgba(&mut self) -> Result<Option<Vec<u8>>, CliError> {
        match self {
            Self::Stdin {
                reader,
                frame_bytes,
            } => {
                let mut buf = vec![0_u8; *frame_bytes];
                let mut got = 0_usize;
                while got < *frame_bytes {
                    let n = reader.read(&mut buf[got..])?;
                    if n == 0 {
                        if got == 0 {
                            return Ok(None);
                        }
                        return Err(CliError::Usage(format!(
                            "truncated RGBA frame on stdin: expected {frame_bytes} bytes, got {got}"
                        )));
                    }
                    got += n;
                }
                Ok(Some(buf))
            }
            Self::Sequence { paths, next, dims } => {
                let Some(path) = paths.get(*next) else {
                    return Ok(None);
                };
                *next += 1;
                let img = image::open(path)?.to_rgba8();
                let img = if img.dimensions() == *dims {
                    img
                } else {
                    image::imageops::resize(
                        &img,
                        dims.0,
                        dims.1,
                        image::imageops::FilterType::Triangle,
                    )
                };
                Ok(Some(img.into_raw()))
            }
            Self::Video {
                stream,
                fps,
                next,
                dims,
            } => {
                let t = *next as f32 / *fps;
                *next += 1;
                let src_dims = stream.dimensions();
                let Some(bytes) = stream.frame_for_time(t)? else {
                    return Ok(None);
                };
                if src_dims == *dims {
                    Ok(Some(bytes.to_vec()))
                } else {
                    let img = RgbaImage::from_raw(src_dims.0, src_dims.1, bytes.to_vec())
                        .ok_or_else(|| CliError::Usage("video frame buffer mismatch".to_owned()))?;
                    let resized = image::imageops::resize(
                        &img,
                        dims.0,
                        dims.1,
                        image::imageops::FilterType::Triangle,
                    );
                    Ok(Some(resized.into_raw()))
                }
            }
        }
    }
}

struct OpenedPipe<'a> {
    frames: PipeFrameIter<'a>,
    dims: (u32, u32),
    total: Option<u32>,
}

fn open_pipe_input<'a>(args: &PipeArgs, stdin: &'a io::Stdin) -> Result<OpenedPipe<'a>, CliError> {
    let fps = args.fps.clamp(1, 240);
    let Some(input) = args.input.as_deref().filter(|p| p.as_os_str() != "-") else {
        let (Some(w), Some(h)) = (args.width, args.height) else {
            return Err(CliError::Usage(
                "reading raw RGBA8 from stdin requires --width and --height".to_owned(),
            ));
        };
        let frame_bytes = (w as usize) * (h as usize) * 4;
        return Ok(OpenedPipe {
            frames: PipeFrameIter::Stdin {
                reader: BufReader::with_capacity(frame_bytes.min(8 * 1024 * 1024), stdin.lock()),
                frame_bytes,
            },
            dims: (w, h),
            total: None,
        });
    };
    match classify_media_path(input) {
        MediaKind::Sequence => {
            let paths = list_sequence_frames(input)?;
            let first_dims = image::image_dimensions(&paths[0])?;
            let dims = (
                args.width.unwrap_or(first_dims.0),
                args.height.unwrap_or(first_dims.1),
            );
            let total = Some(paths.len() as u32);
            Ok(OpenedPipe {
                frames: PipeFrameIter::Sequence {
                    paths,
                    next: 0,
                    dims,
                },
                dims,
                total,
            })
        }
        MediaKind::Video => {
            let media = DynamicMedia::open(input, MediaOptions::default(), fps as f32)?;
            let src_dims = media.dimensions();
            let dims = (
                args.width.unwrap_or(src_dims.0),
                args.height.unwrap_or(src_dims.1),
            );
            let stream = media.open_stream(fps as f32)?;
            Ok(OpenedPipe {
                frames: PipeFrameIter::Video {
                    stream,
                    fps: fps as f32,
                    next: 0,
                    dims,
                },
                dims,
                total: None,
            })
        }
        MediaKind::Static => {
            let first_dims = image::image_dimensions(input)?;
            let dims = (
                args.width.unwrap_or(first_dims.0),
                args.height.unwrap_or(first_dims.1),
            );
            Ok(OpenedPipe {
                frames: PipeFrameIter::Sequence {
                    paths: vec![input.to_path_buf()],
                    next: 0,
                    dims,
                },
                dims,
                total: Some(1),
            })
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "orchestrates pipe input decoding, GPU finish/YUV packing, ffmpeg muxing, and optional QC"
)]
fn cmd_pipe(args: &PipeArgs) -> Result<(), CliError> {
    if !(1..=240).contains(&args.fps) {
        return Err(CliError::Usage(format!(
            "invalid fps {} (must be between 1 and 240)",
            args.fps
        )));
    }
    let t0 = Instant::now();
    let stdin = io::stdin();
    let OpenedPipe {
        frames: mut input_iter,
        dims,
        total: planned_total,
    } = open_pipe_input(args, &stdin)?;
    let fps = args.fps as f32;
    let mut overlay_feed = args
        .overlay
        .as_deref()
        .map(|p| OverlayFeed::open(p, fps))
        .transpose()?;

    let can_pack_yuv =
        dims.0 >= 32 && dims.1 >= 32 && dims.0.is_multiple_of(8) && dims.1.is_multiple_of(2);
    let yuv_fmt = args.encode.yuv_format();
    let mut ff = spawn_ffmpeg(
        &args.out,
        dims,
        args.fps,
        args.encode,
        can_pack_yuv,
        args.audio.as_deref(),
    )?;

    let mut engine = match PipeEngine::new(
        GpuContext::new()?,
        PipeConfig {
            width: dims.0,
            height: dims.1,
            finish: args.finish,
            chromatic_aberration: args.chromatic_aberration,
        },
    ) {
        Ok(e) => e,
        Err(err) => {
            drop(ff.kill());
            drop(ff.wait());
            return Err(err.into());
        }
    };
    if overlay_feed.is_some() {
        engine.enable_overlay();
    }

    let mut frame_count = 0_u32;
    if engine.can_pack_yuv() && can_pack_yuv {
        let mut read_err: Option<CliError> = None;
        let stream_items = std::iter::from_fn(|| match input_iter.next_rgba() {
            Ok(Some(rgba)) => {
                let idx = frame_count;
                frame_count += 1;
                Some((idx, rgba))
            }
            Ok(None) => None,
            Err(err) => {
                read_err = Some(err);
                None
            }
        });
        pipe_yuv(&mut ff, dims, planned_total.unwrap_or(0), t0, |on_frame| {
            engine.render_stream_yuv_with(
                stream_items,
                yuv_fmt,
                |updater, (idx, rgba)| {
                    updater.upload_rgba(rgba)?;
                    if let Some(ov) = &mut overlay_feed
                        && let Some(frame) = ov
                            .next_frame(*idx as f32 / fps)
                            .map_err(|e| LensError::TextureUpdate(e.to_string()))?
                    {
                        updater.update_overlay_rgba(frame.rgba, frame.dims)?;
                    }
                    Ok(*idx)
                },
                on_frame,
            )
        })?;
        if let Some(err) = read_err {
            return Err(err);
        }
    } else {
        let mut rgb_scratch = Vec::with_capacity((dims.0 * dims.1 * 3) as usize);
        let ff_stdin = ff
            .stdin
            .take()
            .ok_or_else(|| CliError::Usage("ffmpeg stdin pipe unavailable".to_owned()))?;
        let mut writer = BufWriter::new(ff_stdin);
        while let Some(rgba) = input_iter.next_rgba()? {
            let idx = frame_count;
            frame_count += 1;
            if let Some(ov) = &mut overlay_feed
                && let Some(frame) = ov.next_frame(idx as f32 / fps)?
            {
                engine.update_overlay_rgba(frame.rgba, frame.dims)?;
            }
            let finished = engine.render_rgba(idx, &rgba)?;
            write_rgb24(&finished, &mut rgb_scratch, &mut writer)?;
        }
        writer.flush()?;
    }

    if frame_count == 0 {
        drop(ff.kill());
        drop(ff.wait());
        return Err(CliError::Usage(
            "no RGBA frames received by pipe".to_owned(),
        ));
    }
    let status = ff.wait()?;
    if !status.success() {
        return Err(CliError::Usage(format!("ffmpeg exited with {status}")));
    }
    if let Some(web_path) = &args.web_out {
        transcode_web_mp4(&args.out, web_path)?;
        println!("wrote web copy -> {}", web_path.display());
    }
    println!(
        "piped {frame_count} frames ({}x{} @ {} fps) in {:.2}s -> {}",
        dims.0,
        dims.1,
        args.fps,
        t0.elapsed().as_secs_f32(),
        args.out.display()
    );
    if args.qc {
        cmd_qc(
            &args.out,
            None,
            None,
            Some(frame_count),
            Some(args.fps),
            None,
        )?;
    }
    Ok(())
}

fn cmd_qc(
    video: &Path,
    shots: Option<&Path>,
    stage: Option<&Path>,
    expected_frames: Option<u32>,
    expected_fps: Option<u32>,
    contact_sheet: Option<PathBuf>,
) -> Result<(), CliError> {
    let mut cfg = VideoQcConfig {
        expected_frames,
        expected_fps,
        contact_sheet_out: contact_sheet,
        ..Default::default()
    };
    if let Some(sp) = shots {
        let tl = load_timeline(sp)?;
        cfg.expected_frames = Some(tl.total_frames());
        cfg.expected_fps = Some(tl.spec().fps);
        cfg.planned_cuts = tl.cut_frames().to_vec();
    } else if let Some(st_path) = stage {
        let st = Stage::load(st_path)?;
        cfg.expected_frames = Some(st.total_frames());
        cfg.expected_fps = Some(st.fps);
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
