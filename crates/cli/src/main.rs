//! Composable CLI for capturing, framing, photographing, filming, and verifying software visuals.

#![expect(
    clippy::print_stdout,
    clippy::print_stderr,
    reason = "CLI binary writes user-facing output and progress to stdout and stderr"
)]

mod audio;
mod daemon;
mod diagnostics;
mod init;
mod inspect;
mod progress;
mod project;
mod selection;
mod vision;
mod watch;

use audio::{Mix, SceneAudio};
use progress::Progress;
use selection::{Export, Selection};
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
    PipeConfig, PipeEngine, PipeFormat, StageEngine, Tone, YuvFormat, write_rgb24,
};
use understudy_build_optics::{
    EasingKind, HandheldSpec, OpticsError, ParamCurve, PhotoRecipe, PhotoRecipeOptions, ShotList,
    ShotSpec, ThemeMode, Timeline,
};
use understudy_build_qc::{
    ContactSheetOptions, LegibilityReport, QcError, ScreenFillReport, VideoQcConfig,
    build_contact_sheet, check_legibility, check_screen_fill, verify_video,
};
use understudy_build_stage::{
    Assets, DynamicMedia, MediaError, MediaKind, MediaOptions, MediaStream, MotionStream,
    MotionTrack, Overlay, Stage, StageError, Track, classify_media_path, list_sequence_frames,
    validate_override_surfaces,
};

#[derive(Debug, Error)]
enum CliError {
    #[error("diagnostic already emitted")]
    Reported,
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
    about = "Direct, render and verify films from stages, footage and authored scenes."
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
enum CliPixelFormat {
    /// Packed 8-bit sRGB RGBA (`width * height * 4` bytes).
    Rgba8,
    /// Packed IEEE 754 binary16 linear HDR RGBA (`width * height * 8` bytes; `.a` carries signed CoC for `--dof`).
    Rgba16f,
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

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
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
    #[command(flatten)]
    Project(project::Task),
    /// Select review frames and check interactions. Write an annotated contact sheet.
    Review(vision::ReviewArgs),
    /// Explain projected geometry, active sources, overlays and sounds at a frame.
    Explain(vision::ExplainArgs),
    /// Discover available commands, their arguments, effects and film formats.
    Capabilities {
        #[arg(long)]
        json: bool,
    },
    /// Probe the GPU, Node.js, FFmpeg and available codecs.
    Doctor {
        #[arg(long)]
        json: bool,
    },
    /// Write example films, a stage, an agent guide and schemas. Preserve existing files.
    Init {
        #[arg(default_value = ".")]
        dir: PathBuf,
    },
    /// Print the Studio authoring and review guide for coding agents.
    Skill,
    /// Summarize the timing and assets of a film, stage or shot list without a GPU.
    Inspect {
        path: PathBuf,
        #[command(flatten)]
        edits: project::Edits,
        #[arg(long)]
        json: bool,
    },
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
    /// Tile multiple images into an aspect-ratio-safe contact sheet PNG.
    Sheet {
        /// Input image paths to tile into the contact sheet.
        #[arg(required = true)]
        images: Vec<PathBuf>,
        #[arg(short, long)]
        out: PathBuf,
        /// Number of columns (default: 1 for 1 image, 2 for 2-4, 3 for 5+).
        #[arg(long)]
        cols: Option<u32>,
        #[arg(long, default_value_t = 720)]
        tile_width: u32,
        #[arg(long, default_value_t = 8)]
        gap: u32,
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
        /// Run in-memory screen-fill and legibility QC and print a JSON summary.
        #[arg(long)]
        qc: bool,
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
        #[arg(long, value_enum, default_value_t = CliFinish::SpaceBlack)]
        finish: CliFinish,
        /// Optional companion device slug placed beside the primary device (e.g. iphone-18-pro).
        #[arg(long)]
        companion_device: Option<String>,
        /// Screen image/video/sequence for --companion-device.
        #[arg(long)]
        companion_page: Option<PathBuf>,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long)]
        frames_dir: Option<PathBuf>,
        #[arg(long, default_value_t = 960)]
        width: u32,
        #[arg(long, default_value_t = 540)]
        height: u32,
    },
    /// Render a film or hardware shot list. Hardware shots also support raw RGB24.
    Render(RenderArgs),
    /// Preview or export a stage with surfaces, camera moves, overlays and sound.
    Stage {
        /// Write newline-delimited progress and output events to stdout.
        #[arg(long)]
        json: bool,
        stage: PathBuf,
        #[command(flatten)]
        selection: Selection,
        /// Keep a live PNG open for edits. Enter a frame number, +/- to step, or q to quit.
        #[arg(long, conflicts_with_all = ["at", "from", "to", "audio", "contact_sheet"])]
        watch: bool,
        /// Times in seconds to render as PNG review frames, e.g. --at 0,2.5,4
        #[arg(
            long,
            value_delimiter = ',',
            allow_hyphen_values = true,
            conflicts_with = "frame"
        )]
        at: Vec<f32>,
        /// Where review frames go (default: review/ next to the stage file).
        #[arg(long)]
        frames_dir: Option<PathBuf>,
        /// Optional contact sheet PNG built directly from --at review frames in memory.
        #[arg(long)]
        contact_sheet: Option<PathBuf>,
        /// Number of columns for --contact-sheet (default: 1 for 1 frame, 2 for 2-4, 3 for 5+).
        #[arg(long)]
        sheet_cols: Option<u32>,
        /// Tile width in pixels for --contact-sheet.
        #[arg(long, default_value_t = 720)]
        sheet_tile_width: u32,
        #[arg(short, long)]
        out: Option<PathBuf>,
        /// A soundtrack to mix with stage cues and trim or pad to the picture.
        #[arg(long, conflicts_with = "frame")]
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
        /// Write newline-delimited progress and output events to stdout.
        #[arg(long)]
        json: bool,
        /// Frame sequence directory/pattern or video clip; omit (or pass '-') to read raw RGBA8
        /// frames from stdin.
        #[arg(long)]
        input: Option<PathBuf>,
        /// Raw packed RGBA8 or RGBA16F frame file (requires --width and --height).
        #[arg(long, conflicts_with = "input")]
        input_raw: Option<PathBuf>,
        /// Frame width in pixels (required when reading raw RGBA8 from stdin).
        #[arg(long)]
        width: Option<u32>,
        /// Frame height in pixels (required when reading raw RGBA8 from stdin).
        #[arg(long)]
        height: Option<u32>,
        #[arg(long, default_value_t = 30)]
        fps: u32,
        /// Raw stdin pixel layout: `rgba8` (sRGB, 4 bytes/px) or `rgba16f` (linear HDR + CoC, 8 bytes/px).
        #[arg(long, value_enum, default_value_t = CliPixelFormat::Rgba8)]
        pixel_format: CliPixelFormat,
        /// Run optical half-resolution bokeh depth of field using signed CoC pixels in `.a` (requires `--pixel-format rgba16f`).
        #[arg(long)]
        dof: bool,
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
        /// Fail if the input stream ends with a different frame count than expected.
        #[arg(long)]
        expected_frames: Option<u32>,
        /// Run studio QC verification on the output MP4 immediately after encoding.
        #[arg(long)]
        qc: bool,
    },
    /// Verify an encoded MP4 with ffprobe, signalstats, tblend, and optional contact sheet.
    Qc(QcArgs),
    /// Inspect or stop the background warm GPU and authoring daemon.
    Daemon {
        #[command(subcommand)]
        action: daemon::DaemonAction,
    },
    #[command(name = "__daemon", hide = true)]
    InternalDaemon,
}

fn machine_output() -> bool {
    std::env::args_os()
        .skip(1)
        .take_while(|a| a != "--")
        .any(|a| a == "--json")
}

fn main() -> std::process::ExitCode {
    if let Some(code) = daemon::try_dispatch() {
        return code;
    }
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(CliError::Reported) => std::process::ExitCode::FAILURE,
        Err(CliError::Io(e)) if e.kind() == io::ErrorKind::BrokenPipe => {
            std::process::ExitCode::SUCCESS
        }
        Err(err) => {
            if machine_output() {
                eprintln!("{}", diagnostics::error(&err));
            } else {
                eprintln!("error: {err}");
            }
            std::process::ExitCode::FAILURE
        }
    }
}

#[expect(
    clippy::too_many_lines,
    reason = "top-level CLI subcommand argument dispatch"
)]
fn run() -> Result<(), CliError> {
    let cli = Cli::try_parse().or_else(|e| {
        if machine_output() && e.use_stderr() {
            eprintln!("{}",serde_json::json!({"version":1,"event":"error","code":"arguments","message":e.to_string()}));
            Err(CliError::Reported)
        } else {
            e.exit()
        }
    })?;
    match cli.command {
        Commands::Project(task) => project::run(&serde_json::to_value(task)?),
        Commands::Review(args) if project::is_film(&args.path) => {
            project::run(&serde_json::json!({"action":"review","args":args}))
        }
        Commands::Explain(args) if project::is_film(&args.path) => {
            project::run(&serde_json::json!({"action":"explain","args":args}))
        }
        Commands::Review(args) => vision::review(args),
        Commands::Explain(args) => vision::explain(args),
        Commands::Doctor { json } => diagnostics::doctor(json),
        Commands::Capabilities { json } => diagnostics::capabilities(json),
        Commands::Init { dir } => init::init(&dir),
        Commands::Skill => {
            print!("{}", include_str!("SKILL.md"));
            Ok(())
        }
        Commands::Inspect { path, json, edits }
            if edits.requested() || project::authored(&path) =>
        {
            project::run(
                &serde_json::json!({"action":"inspect","path":path,"json":json,"args":edits}),
            )
        }
        Commands::Inspect { path, json, .. } => inspect::inspect(&path, json),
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
        Commands::Sheet {
            images,
            out,
            cols,
            tile_width,
            gap,
        } => cmd_sheet(&images, &out, cols, tile_width, gap),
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
            qc,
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
            framing: PhotoFraming {
                include_chrome: !no_chrome,
                align_top,
                unclamped,
            },
            companion_device,
            companion_page,
            qc,
        }),
        Commands::Preview {
            shots,
            page,
            hdri,
            desk_tex,
            finish,
            companion_device,
            companion_page,
            out,
            frames_dir,
            width,
            height,
        } => cmd_preview(PreviewArgs {
            shots,
            page,
            hdri,
            desk_tex,
            finish,
            companion_device,
            companion_page,
            out,
            frames_dir,
            dims: (width, height),
        }),
        Commands::Render(args) if project::is_film(&args.shots) => render_project(&args),
        Commands::Render(args) if args.scene.is_some() => Err(CliError::Usage(
            "--scene requires a film with named scenes".into(),
        )),
        Commands::Render(args) => cmd_render(args),
        Commands::Stage {
            watch,
            json,
            selection,
            stage,
            at,
            frames_dir,
            contact_sheet,
            sheet_cols,
            sheet_tile_width,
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
            watch,
            json,
            selection,
            stage,
            at,
            frames_dir,
            contact_sheet,
            sheet_cols,
            sheet_tile_width,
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
            json,
            input,
            input_raw,
            width,
            height,
            fps,
            pixel_format,
            dof,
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
            expected_frames,
            qc,
        } => {
            let pipe_format = match (pixel_format, dof) {
                (CliPixelFormat::Rgba8, false) => PipeFormat::Rgba8Srgb,
                (CliPixelFormat::Rgba8, true) => {
                    return Err(CliError::Usage(
                        "--dof requires --pixel-format rgba16f so signed CoC can travel in alpha"
                            .to_owned(),
                    ));
                }
                (CliPixelFormat::Rgba16f, depth_of_field) => {
                    PipeFormat::Rgba16Float { depth_of_field }
                }
            };
            cmd_pipe(&PipeArgs {
                json,
                input,
                input_raw,
                width,
                height,
                fps,
                format: pipe_format,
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
                expected_frames,
                qc,
            })
        }
        Commands::Qc(args) => cmd_qc(args),
        Commands::Daemon { action } => daemon::cmd_daemon(action),
        Commands::InternalDaemon => daemon::serve(),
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

const DEFAULT_SHEET_GAP_PX: u32 = 8;

fn save_png_fast(img: &RgbaImage, path: &Path) -> Result<(), CliError> {
    use image::ImageEncoder as _;
    use image::codecs::png::{CompressionType, FilterType, PngEncoder};
    let file = File::create(path)?;
    let writer = BufWriter::with_capacity(256 * 1024, file);
    let encoder = PngEncoder::new_with_quality(writer, CompressionType::Fast, FilterType::Sub);
    encoder.write_image(
        img.as_raw(),
        img.width(),
        img.height(),
        image::ExtendedColorType::Rgba8,
    )?;
    Ok(())
}

fn ensure_parent_dir(path: &Path) -> Result<(), CliError> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    Ok(())
}

const fn default_sheet_cols(count: usize) -> u32 {
    match count {
        0 | 1 => 1,
        2..=4 => 2,
        _ => 3,
    }
}

fn resolve_sheet_options(
    frame_count: usize,
    cols: Option<u32>,
    tile_width: u32,
    gap_px: u32,
    cols_flag: &str,
) -> Result<ContactSheetOptions, CliError> {
    if cols == Some(0) {
        return Err(CliError::Usage(format!("{cols_flag} must be at least 1")));
    }
    Ok(ContactSheetOptions {
        cols: cols.unwrap_or_else(|| default_sheet_cols(frame_count)),
        tile_width,
        gap_px,
    })
}

fn save_contact_sheet(
    frames: &[RgbaImage],
    out: &Path,
    options: ContactSheetOptions,
) -> Result<RgbaImage, CliError> {
    let sheet = build_contact_sheet(frames, options)?;
    ensure_parent_dir(out)?;
    save_png_fast(&sheet, out)?;
    Ok(sheet)
}

fn decode_images_parallel(paths: &[PathBuf]) -> Result<Vec<RgbaImage>, CliError> {
    if paths.len() <= 1 {
        return paths
            .iter()
            .map(|p| Ok(image::open(p)?.to_rgba8()))
            .collect();
    }
    let workers = std::thread::available_parallelism()
        .map_or(4, std::num::NonZeroUsize::get)
        .min(paths.len());
    let chunk_size = paths.len().div_ceil(workers);
    let results: Vec<Result<Vec<RgbaImage>, CliError>> = std::thread::scope(|s| {
        let mut handles = Vec::with_capacity(workers);
        for chunk in paths.chunks(chunk_size) {
            handles.push(s.spawn(move || {
                chunk
                    .iter()
                    .map(|p| Ok(image::open(p)?.to_rgba8()))
                    .collect::<Result<Vec<_>, CliError>>()
            }));
        }
        handles
            .into_iter()
            .map(|h| {
                h.join().map_err(|panic| {
                    CliError::Usage(format!("image decode thread panicked: {panic:?}"))
                })?
            })
            .collect()
    });
    let mut frames = Vec::with_capacity(paths.len());
    for batch in results {
        frames.extend(batch?);
    }
    Ok(frames)
}

fn cmd_sheet(
    images: &[PathBuf],
    out: &Path,
    cols: Option<u32>,
    tile_width: u32,
    gap: u32,
) -> Result<(), CliError> {
    if images.is_empty() {
        return Err(CliError::Usage(
            "pass at least one input image for studio sheet".to_owned(),
        ));
    }
    let options = resolve_sheet_options(images.len(), cols, tile_width, gap, "--cols")?;
    let t0 = Instant::now();
    let frames = decode_images_parallel(images)?;
    let sheet = save_contact_sheet(&frames, out, options)?;
    println!(
        "contact sheet {}x{} ({} images, {} cols) in {:.2}s -> {}",
        sheet.width(),
        sheet.height(),
        frames.len(),
        options.cols,
        t0.elapsed().as_secs_f32(),
        out.display()
    );
    Ok(())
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
    ensure_parent_dir(out)?;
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
    ensure_parent_dir(out)?;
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

struct PhotoFraming {
    include_chrome: bool,
    align_top: bool,
    unclamped: bool,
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
    framing: PhotoFraming,
    companion_device: Option<String>,
    companion_page: Option<PathBuf>,
    qc: bool,
}

struct PhotoQcSummary {
    passed: bool,
    screen_fill: ScreenFillReport,
    legibility: LegibilityReport,
    failures: Vec<String>,
}

fn evaluate_photo_qc(img: &RgbaImage, theme: ThemeMode, clamp_to_screen: bool) -> PhotoQcSummary {
    let screen_fill = check_screen_fill(img, 0.02);
    let legibility = check_legibility(img, theme);
    let mut failures = Vec::new();
    if clamp_to_screen && !screen_fill.passed {
        failures.push(format!("screen fill: {}", screen_fill.note));
    }
    if !legibility.passed {
        failures.push(format!("legibility: {}", legibility.note));
    }
    PhotoQcSummary {
        passed: failures.is_empty(),
        screen_fill,
        legibility,
        failures,
    }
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
            include_chrome: args.framing.include_chrome,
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
                align_top: args.framing.align_top,
                clamp_to_screen: !args.framing.unclamped && args.dist_h.is_none(),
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
                include_chrome: args.framing.include_chrome,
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
        if args.framing.unclamped {
            shot.clamp_to_screen = false;
        }
    }

    let render_chassis = args.recipe.is_some()
        || args.framing.unclamped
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
    ensure_parent_dir(&args.out)?;
    img.save(&args.out)?;
    let clamp_to_screen = tl.spec().shots.first().is_some_and(|s| s.clamp_to_screen);
    if args.qc {
        let report = evaluate_photo_qc(&img, theme, clamp_to_screen);
        eprintln!(
            "rendered {}x{} photo -> {} (fill: {}, legibility: {})",
            img.width(),
            img.height(),
            args.out.display(),
            report.screen_fill.note,
            report.legibility.note
        );
        let summary = serde_json::json!({
            "passed": report.passed,
            "screen_fill": &report.screen_fill,
            "legibility": &report.legibility,
        });
        println!("{}", serde_json::to_string_pretty(&summary)?);
        if !report.passed {
            return Err(CliError::Usage(format!(
                "photo QC failed: {}",
                report.failures.join("; ")
            )));
        }
        return Ok(());
    }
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

fn resolve_optional_asset_path(
    override_path: Option<PathBuf>,
    spec_path: Option<&str>,
    shots_path: &Path,
) -> Option<PathBuf> {
    override_path.or_else(|| {
        spec_path.map(|s| {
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
    })
}

fn resolve_asset_path(
    override_path: Option<PathBuf>,
    spec_path: Option<&str>,
    shots_path: &Path,
    flag_name: &str,
) -> Result<PathBuf, CliError> {
    resolve_optional_asset_path(override_path, spec_path, shots_path).ok_or_else(|| {
        CliError::Usage(format!(
            "missing {flag_name}: pass --{flag_name} or set it in shots.json"
        ))
    })
}

fn timeline_needs_chassis(
    tl: &Timeline,
    desk_tex: Option<&Path>,
    companion_device: Option<&str>,
) -> bool {
    desk_tex.is_some()
        || companion_device.is_some()
        || tl.spec().companion.is_some()
        || tl.spec().shots.iter().any(|s| !s.clamp_to_screen)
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

struct PreviewArgs {
    shots: PathBuf,
    page: Option<PathBuf>,
    hdri: Option<PathBuf>,
    desk_tex: Option<PathBuf>,
    finish: CliFinish,
    companion_device: Option<String>,
    companion_page: Option<PathBuf>,
    out: PathBuf,
    frames_dir: Option<PathBuf>,
    dims: (u32, u32),
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct PreviewSample {
    shot_index: usize,
    frame_index: u32,
    label: &'static str,
    file_name: String,
}

fn preview_samples_for_timeline(tl: &Timeline) -> Vec<PreviewSample> {
    let mut samples = Vec::with_capacity(tl.spans().len() * 2);
    for span in tl.spans() {
        let shot_num = span.index + 1;
        let start_f = span.start_frame;
        let end_f = span.start_frame + span.frame_count.saturating_sub(1);
        if start_f == end_f {
            samples.push(PreviewSample {
                shot_index: span.index,
                frame_index: start_f,
                label: "still",
                file_name: format!("shot-{shot_num}.png"),
            });
        } else {
            samples.push(PreviewSample {
                shot_index: span.index,
                frame_index: start_f,
                label: "start",
                file_name: format!("shot-{shot_num}-start.png"),
            });
            samples.push(PreviewSample {
                shot_index: span.index,
                frame_index: end_f,
                label: "end",
                file_name: format!("shot-{shot_num}-end.png"),
            });
        }
    }
    samples
}

fn cmd_preview(args: PreviewArgs) -> Result<(), CliError> {
    let t0 = Instant::now();
    let tl = load_timeline(&args.shots)?;
    let page_path = resolve_asset_path(
        args.page,
        tl.spec().page_image.as_deref(),
        &args.shots,
        "page",
    )?;
    let hdri_path =
        resolve_optional_asset_path(args.hdri, tl.spec().hdri_path.as_deref(), &args.shots);

    let render_chassis = timeline_needs_chassis(
        &tl,
        args.desk_tex.as_deref(),
        args.companion_device.as_deref(),
    );
    let (mut engine, page_media) = build_engine(
        &tl,
        &EngineAssets {
            page_path: &page_path,
            hdri_path: hdri_path.as_deref(),
            desk_path: args.desk_tex.as_deref(),
            dims: args.dims,
            render_chassis,
            finish: args.finish.into(),
        },
    )?;
    attach_companion_for_timeline(
        &mut engine,
        &tl,
        &args.shots,
        &page_path,
        args.companion_device.as_deref(),
        args.companion_page.as_deref(),
    )?;
    if let Some(dir) = &args.frames_dir {
        fs::create_dir_all(dir)?;
    }

    let samples = preview_samples_for_timeline(&tl);
    let mut preview_frames: Vec<RgbaImage> = Vec::with_capacity(samples.len());
    let mut fill_failures = 0_usize;
    let fps = tl.spec().fps as f32;

    for sample in &samples {
        if let Some(media) = &page_media {
            let frame_img = media.frame_at(sample.frame_index as f32 / fps)?;
            engine.update_page_image(&frame_img)?;
        }
        let cam = tl.frame_at_size(sample.frame_index, args.dims)?;
        let img = engine.render_image(&cam)?;
        let fill = check_screen_fill(&img, 0.02);
        let leg = check_legibility(&img, tl.spec().theme);
        if !fill.passed && tl.spec().shots[sample.shot_index].clamp_to_screen {
            fill_failures += 1;
        }
        if let Some(dir) = &args.frames_dir {
            img.save(dir.join(&sample.file_name))?;
        }
        eprintln!(
            "shot {} ({:>5}, f={:<3}): dist={:.3}m focus={:.3}m fill={} contrast={}",
            sample.shot_index + 1,
            sample.label,
            sample.frame_index,
            cam.dist_m,
            cam.focus_dist_m,
            if fill.passed { "ok" } else { "LEAK" },
            leg.contrast_span
        );
        preview_frames.push(img);
    }

    save_contact_sheet(
        &preview_frames,
        &args.out,
        ContactSheetOptions {
            cols: (preview_frames.len() as u32).clamp(1, 2),
            tile_width: 720,
            gap_px: 4,
        },
    )?;
    println!(
        "preview ready in {:.2}s ({} frames, {} screen-fill warnings) -> {}",
        t0.elapsed().as_secs_f32(),
        preview_frames.len(),
        fill_failures,
        args.out.display()
    );
    Ok(())
}

#[derive(clap::Args)]
struct RenderArgs {
    /// Write newline-delimited progress and output events to stdout.
    #[arg(long)]
    json: bool,
    /// Select a named scene in a film project.
    #[arg(long)]
    scene: Option<String>,
    shots: PathBuf,
    #[command(flatten)]
    selection: Selection,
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
    #[arg(long, conflicts_with = "frame")]
    web_out: Option<PathBuf>,
    #[arg(long, value_enum, default_value_t = CliEncoder::X264)]
    encoder: CliEncoder,
    #[arg(long, value_enum, default_value_t = CliPreset::Slow)]
    preset: CliPreset,
    #[arg(long, default_value_t = 14)]
    crf: u8,
    #[arg(long, conflicts_with_all = ["frame", "web_out", "out", "json"])]
    raw: bool,
}

fn render_project_request(args: &RenderArgs) -> Result<serde_json::Value, CliError> {
    if args.page.is_some()
        || args.hdri.is_some()
        || args.desk_tex.is_some()
        || args.overlay.is_some()
        || args.companion_device.is_some()
        || args.companion_page.is_some()
        || args.web_out.is_some()
        || args.raw
    {
        return Err(CliError::Usage(
            "hardware options require a shot list. Use studio export for film options".into(),
        ));
    }
    let encoder = match args.encoder {
        CliEncoder::X264 => "x264",
        CliEncoder::Videotoolbox => "videotoolbox",
    };
    Ok(serde_json::json!({
        "action":"export", "path":args.shots, "out":args.out, "json":args.json,
        "args":args.selection, "scene":args.scene, "encoder":encoder,
        "speed":args.preset.as_str(), "crf":args.crf
    }))
}

fn render_project(args: &RenderArgs) -> Result<(), CliError> {
    project::run(&render_project_request(args)?)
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
    let page_path = resolve_optional_asset_path(
        cli_page.map(Path::to_path_buf),
        spec_comp.and_then(|c| c.page_image.as_deref()),
        shots_path,
    )
    .unwrap_or_else(|| default_page.to_path_buf());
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
    let hdri_path =
        resolve_optional_asset_path(args.hdri, tl.spec().hdri_path.as_deref(), &args.shots);

    let dims = (tl.spec().width, tl.spec().height);
    let render_chassis = timeline_needs_chassis(
        &tl,
        args.desk_tex.as_deref(),
        args.companion_device.as_deref(),
    );
    let export = args
        .selection
        .resolve(tl.total_frames(), args.out.as_deref())?;

    let fps = tl.spec().fps as f32;
    let mut overlay_feed = args
        .overlay
        .as_deref()
        .map(|p| OverlayFeed::open(p, fps))
        .transpose()?;
    let range = export.range();
    let total = range.len() as u32;
    let mut progress = Progress {
        json: args.json,
        start: t0,
        total: Some(total),
        sink: None,
    };
    if args.raw || matches!(export, Export::Still { .. }) {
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
        for f in range {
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
            if let Export::Still { path, .. } = export {
                ensure_parent_dir(path)?;
                engine.render_image(&cam)?.save(path)?;
                progress.finish(path, 1);
                return Ok(());
            }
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
    let mut ff = spawn_ffmpeg(
        &mp4_path,
        Video {
            dims,
            fps: tl.spec().fps,
            encode,
            yuv_input: can_pack_yuv,
            audio: Mix::default(),
        },
    )?;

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
        let cameras: Vec<_> = range.map(|f| tl.frame(f)).collect::<Result<Vec<_>, _>>()?;
        pipe_yuv(&mut ff, dims, &mut progress, |on_frame| {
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
        for (offset, f) in range.enumerate() {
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
            progress.update(f, offset as u32 + 1);
        }
        writer.flush()?;
    }

    let status = ff.wait()?;
    if !status.success() {
        return Err(CliError::Usage(format!("ffmpeg exited with {status}")));
    }

    if let Some(web_path) = args.web_out {
        transcode_web_mp4(&mp4_path, &web_path)?;
        eprintln!("wrote web copy -> {}", web_path.display());
    }

    progress.finish(&mp4_path, total);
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

struct Video<'a> {
    dims: (u32, u32),
    fps: u32,
    encode: Encode,
    yuv_input: bool,
    audio: Mix<'a>,
}

fn spawn_ffmpeg(mp4_path: &Path, video: Video<'_>) -> Result<std::process::Child, CliError> {
    let Video {
        dims,
        fps,
        encode,
        yuv_input,
        audio,
    } = video;
    ensure_parent_dir(mp4_path)?;
    let size_arg = format!("{}x{}", dims.0, dims.1);
    let fps_arg = fps.to_string();
    let crf_arg = encode.crf.to_string();
    let vt_q = if encode.crf <= 16 { "78" } else { "65" };

    let mut cmd = Command::new("ffmpeg");
    cmd.args([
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
    ]);
    if yuv_input {
        cmd.args([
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
        cmd.args(["-i", "-"]);
    }

    audio.attach(&mut cmd)?;
    if !yuv_input {
        cmd.args(["-vf", "scale=in_range=full:out_range=tv,format=yuv420p"]);
    }
    match encode.encoder {
        CliEncoder::X264 => {
            cmd.args([
                "-c:v",
                "libx264",
                "-preset",
                encode.preset.as_str(),
                "-crf",
                &crf_arg,
            ]);
        }
        CliEncoder::Videotoolbox => {
            cmd.args(["-c:v", "h264_videotoolbox", "-q:v", vt_q]);
        }
    }
    cmd.args([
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

    Ok(cmd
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
    progress: &mut Progress<'_>,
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

    let mut done = 0_u32;
    render(&mut |frame, yuv_bytes| {
        done += 1;
        let mut buf = rx_free
            .recv()
            .map_err(|e| LensError::Readback(format!("writer closed early: {e}")))?;
        buf.copy_from_slice(yuv_bytes);
        tx_full
            .send(buf)
            .map_err(|e| LensError::Readback(format!("writer send failed: {e}")))?;
        progress.update(frame, done);
        Ok(())
    })?;
    drop(tx_full);
    writer_handle
        .join()
        .map_err(|panic| CliError::Usage(format!("writer thread panicked: {panic:?}")))??;
    Ok(())
}

struct StageArgs {
    watch: bool,
    json: bool,
    selection: Selection,
    stage: PathBuf,
    at: Vec<f32>,
    frames_dir: Option<PathBuf>,
    contact_sheet: Option<PathBuf>,
    sheet_cols: Option<u32>,
    sheet_tile_width: u32,
    out: Option<PathBuf>,
    audio: Option<PathBuf>,
    motion: Option<PathBuf>,
    overlay: Option<PathBuf>,
    scale: f32,
    svg_scale: f32,
    finish: Finish,
    encode: Encode,
}

fn validate_stage_args(args: &StageArgs) -> Result<(), CliError> {
    if args.contact_sheet.is_some() && args.at.is_empty() {
        return Err(CliError::Usage(
            "--contact-sheet requires --at <t,...>".to_owned(),
        ));
    }
    if args.sheet_cols == Some(0) {
        return Err(CliError::Usage(
            "--sheet-cols must be at least 1".to_owned(),
        ));
    }
    if args.at.is_empty() && args.out.is_none() {
        return Err(CliError::Usage(
            "pass --at <t,...> for review frames or --out <film.mp4>".to_owned(),
        ));
    }
    Ok(())
}

fn load_stage(args: &StageArgs) -> Result<Stage, CliError> {
    let mut stage = Stage::load(&args.stage)?;
    append_cli_overlay(&mut stage, args.overlay.as_deref())?;
    stage.scale(args.scale);
    stage.validate()?;
    Ok(stage)
}

fn cmd_stage(args: &StageArgs) -> Result<(), CliError> {
    if args.watch {
        return watch::run(args);
    }
    validate_stage_args(args)?;
    let t0 = Instant::now();
    let stage = load_stage(args)?;
    let dims = (stage.width, stage.height);
    let base = args.stage.parent().unwrap_or_else(|| Path::new("."));

    let export = args
        .selection
        .resolve(stage.total_frames(), args.out.as_deref())?;
    let range = export.range();
    let mut progress = Progress {
        json: args.json,
        start: t0,
        total: Some(range.len() as u32),
        sink: None,
    };
    if args.out.is_none() && args.selection.has_bounds() {
        return Err(CliError::Usage("--from and --to require --out".into()));
    }
    let mp4 = args
        .out
        .as_ref()
        .filter(|_| matches!(export, Export::Film(_)));
    if mp4.is_some() && !(dims.0.is_multiple_of(8) && dims.1.is_multiple_of(2)) {
        return Err(CliError::Usage(format!(
            "MP4 output needs a width divisible by 8 and an even height (got {}x{})",
            dims.0, dims.1
        )));
    }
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

    let preloaded_motion = if args.at.is_empty() && matches!(export, Export::Film(_)) {
        None
    } else {
        load_motion_track(args.motion.as_deref(), &stage)?
    };
    let mut review = Review {
        stage: &stage,
        assets: &assets,
        engine: &mut engine,
        motion: preloaded_motion.as_ref(),
    };
    if let Export::Still { index, path } = export {
        ensure_parent_dir(path)?;
        save_png_fast(&review.frame(index)?, path)?;
        progress.finish(path, 1);
        return Ok(());
    }
    if !args.at.is_empty() {
        review.stills(args)?;
    }
    if let Some(path) = mp4 {
        let total = range.len() as u32;
        let mut ff = spawn_ffmpeg(
            path,
            Video {
                dims,
                fps: stage.fps,
                encode: args.encode,
                yuv_input: true,
                audio: Mix {
                    bed: args.audio.as_deref(),
                    scene: Some(SceneAudio {
                        clips: &stage.audio,
                        base,
                        offset: f64::from(range.start) / f64::from(stage.fps),
                    }),
                },
            },
        )?;
        review.encode(Film {
            ff: &mut ff,
            format: args.encode.yuv_format(),
            range,
            motion_path: args.motion.as_deref(),
            progress: &mut progress,
        })?;
        let status = ff.wait()?;
        if !status.success() {
            return Err(CliError::Usage(format!("ffmpeg exited with {status}")));
        }
        progress.finish(path, total);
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

struct Review<'a> {
    stage: &'a Stage,
    assets: &'a Assets,
    engine: &'a mut StageEngine,
    motion: Option<&'a MotionTrack>,
}

impl Review<'_> {
    fn encode(&mut self, film: Film<'_, '_>) -> Result<(), CliError> {
        enum LiveMotion<'a> {
            None,
            Preloaded(&'a MotionTrack),
            Stdin(MotionStream<io::StdinLock<'a>>),
            File(MotionStream<BufReader<File>>),
        }

        let stage = self.stage;
        let assets = self.assets;
        let dims = (stage.width, stage.height);
        let fps = stage.fps as f32;

        let mut dynamic = if assets.has_dynamic_media() {
            Some(assets.open_range_streams(fps, film.range.clone())?)
        } else {
            None
        };

        let stdin = io::stdin();
        let mut motion = match (self.motion, film.motion_path) {
            (Some(track), _) => LiveMotion::Preloaded(track),
            (None, Some(p)) if p.as_os_str() == "-" => {
                LiveMotion::Stdin(MotionStream::new(stdin.lock())?)
            }
            (None, Some(p)) => LiveMotion::File(MotionStream::new(BufReader::new(File::open(p)?))?),
            (None, None) => LiveMotion::None,
        };

        pipe_yuv(film.ff, dims, film.progress, |on_frame| {
            self.engine.render_stream_yuv_with(
                film.range,
                film.format,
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

    fn stills(&mut self, args: &StageArgs) -> Result<(), CliError> {
        let base = args.stage.parent().unwrap_or_else(|| Path::new("."));
        let dir = args
            .frames_dir
            .clone()
            .unwrap_or_else(|| base.join("review"));
        fs::create_dir_all(&dir)?;
        let mut rendered: Vec<(PathBuf, u32, RgbaImage)> = Vec::with_capacity(args.at.len());
        for &t in &args.at {
            if !t.is_finite() || t < 0.0 || t > self.stage.duration_sec {
                return Err(CliError::Usage(format!(
                    "review time {t} outside the stage"
                )));
            }
            let index =
                ((t * self.stage.fps as f32).round() as u32).min(self.stage.total_frames() - 1);
            let img = self.frame(index)?;
            rendered.push((dir.join(format!("t{t}.png")), index, img));
        }
        // Encode all review PNGs in parallel across cores.
        std::thread::scope(|s| -> Result<(), CliError> {
            let handles: Vec<_> = rendered
                .iter()
                .map(|(path, _, img)| s.spawn(|| save_png_fast(img, path)))
                .collect();
            for handle in handles {
                handle.join().map_err(|panic| {
                    CliError::Usage(format!("PNG save worker panicked: {panic:?}"))
                })??;
            }
            Ok(())
        })?;
        for (path, index, _) in &rendered {
            if args.json {
                println!(
                    "{}",
                    serde_json::json!({"event":"still","output":path,"frame":index})
                );
            } else {
                println!("{}", path.display());
            }
        }
        if let Some(path) = &args.contact_sheet {
            let frames: Vec<RgbaImage> = rendered.into_iter().map(|(_, _, img)| img).collect();
            let opts = resolve_sheet_options(
                frames.len(),
                args.sheet_cols,
                args.sheet_tile_width,
                DEFAULT_SHEET_GAP_PX,
                "--sheet-cols",
            )?;
            let sheet = save_contact_sheet(&frames, path, opts)?;
            if args.json {
                println!(
                    "{}",
                    serde_json::json!({"event":"sheet","output":path,"frames":frames.len()})
                );
            } else {
                println!(
                    "contact sheet {}x{} ({} frames, {} cols) -> {}",
                    sheet.width(),
                    sheet.height(),
                    frames.len(),
                    opts.cols,
                    path.display()
                );
            }
        }
        Ok(())
    }

    fn frame(&mut self, index: u32) -> Result<RgbaImage, CliError> {
        let ov = self.motion.and_then(|m| m.for_frame(index));
        let frame = self.stage.frame_with_override(index, self.assets, ov);
        for (img_idx, img) in self.assets.sample_dynamic_at(frame.time)? {
            self.engine.update_image(img_idx, &img)?;
        }
        Ok(self.engine.render_image(&frame)?)
    }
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

struct Film<'a, 'b> {
    ff: &'a mut std::process::Child,
    format: YuvFormat,
    range: std::ops::Range<u32>,
    motion_path: Option<&'a Path>,
    progress: &'a mut Progress<'b>,
}

fn transcode_web_mp4(mp4_path: &Path, web_path: &Path) -> Result<(), CliError> {
    ensure_parent_dir(web_path)?;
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
    json: bool,
    input: Option<PathBuf>,
    input_raw: Option<PathBuf>,
    width: Option<u32>,
    height: Option<u32>,
    fps: u32,
    format: PipeFormat,
    overlay: Option<PathBuf>,
    audio: Option<PathBuf>,
    out: PathBuf,
    web_out: Option<PathBuf>,
    finish: Finish,
    chromatic_aberration: bool,
    encode: Encode,
    expected_frames: Option<u32>,
    qc: bool,
}

enum PipeFrameIter {
    Stdin(PipeStdinReader),
    RawFile {
        reader: BufReader<File>,
        frame_bytes: usize,
        single_frame: bool,
        done: bool,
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

struct PipeStdinReader {
    rx: std::sync::mpsc::Receiver<Result<Option<Vec<u8>>, String>>,
    recycle_tx: Option<std::sync::mpsc::SyncSender<Vec<u8>>>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl PipeStdinReader {
    fn spawn(frame_bytes: usize, single_frame: bool) -> Self {
        let slots = if single_frame { 1 } else { 2 };
        let (tx, rx) = std::sync::mpsc::sync_channel::<Result<Option<Vec<u8>>, String>>(slots);
        let (recycle_tx, recycle_rx) = std::sync::mpsc::sync_channel::<Vec<u8>>(slots);
        for _ in 0..slots {
            drop(recycle_tx.send(vec![0_u8; frame_bytes]));
        }
        let handle = std::thread::spawn(move || {
            let stdin = io::stdin();
            let mut reader = stdin.lock();
            while let Ok(mut buf) = recycle_rx.recv() {
                let mut got = 0_usize;
                let res = loop {
                    match reader.read(&mut buf[got..]) {
                        Ok(0) => {
                            if got == 0 {
                                break Ok(None);
                            }
                            break Err(format!(
                                "truncated frame on stdin: expected {frame_bytes} bytes, got {got}"
                            ));
                        }
                        Ok(n) => {
                            got += n;
                            if got == frame_bytes {
                                break Ok(Some(buf));
                            }
                        }
                        Err(e) => break Err(e.to_string()),
                    }
                };
                let done = matches!(&res, Ok(None) | Err(_)) || single_frame;
                if tx.send(res).is_err() || done {
                    break;
                }
            }
        });
        Self {
            rx,
            recycle_tx: Some(recycle_tx),
            handle: Some(handle),
        }
    }

    fn next_frame(&self) -> Result<Option<Vec<u8>>, CliError> {
        match self.rx.recv() {
            Ok(Ok(frame)) => Ok(frame),
            Ok(Err(msg)) => Err(CliError::Usage(msg)),
            Err(_) => Ok(None),
        }
    }

    fn recycle(&self, buf: Vec<u8>) {
        if let Some(tx) = &self.recycle_tx {
            drop(tx.try_send(buf));
        }
    }
}

impl Drop for PipeStdinReader {
    fn drop(&mut self) {
        self.recycle_tx.take();
        if let Some(handle) = self.handle.take() {
            drop(handle.join());
        }
    }
}

impl PipeFrameIter {
    fn next_rgba(&mut self) -> Result<Option<Vec<u8>>, CliError> {
        match self {
            Self::Stdin(reader) => reader.next_frame(),
            Self::RawFile {
                reader,
                frame_bytes,
                single_frame,
                done,
            } => {
                if *done {
                    return Ok(None);
                }
                let mut buf = vec![0_u8; *frame_bytes];
                let mut got = 0_usize;
                while got < *frame_bytes {
                    match reader.read(&mut buf[got..])? {
                        0 => {
                            *done = true;
                            if got == 0 {
                                return Ok(None);
                            }
                            return Err(CliError::Usage(format!(
                                "truncated raw frame: expected {frame_bytes} bytes, got {got}"
                            )));
                        }
                        n => got += n,
                    }
                }
                if *single_frame {
                    *done = true;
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

    fn recycle(&self, buf: Vec<u8>) {
        if let Self::Stdin(reader) = self {
            reader.recycle(buf);
        }
    }
}

struct OpenedPipe {
    frames: PipeFrameIter,
    dims: (u32, u32),
    total: Option<u32>,
}

fn open_raw_pipe_input(
    raw_path: &Path,
    args: &PipeArgs,
    single_frame: bool,
) -> Result<OpenedPipe, CliError> {
    let (Some(w), Some(h)) = (args.width, args.height) else {
        return Err(CliError::Usage(
            "reading raw frames from --input-raw requires --width and --height".to_owned(),
        ));
    };
    let frame_bytes = (w as usize) * (h as usize) * args.format.bytes_per_pixel();
    let file = File::open(raw_path)?;
    let len = file.metadata().ok().map(|m| m.len() as usize);
    let total = if single_frame {
        Some(1)
    } else {
        len.filter(|l| frame_bytes > 0 && l.is_multiple_of(frame_bytes))
            .map(|l| (l / frame_bytes) as u32)
    };
    Ok(OpenedPipe {
        frames: PipeFrameIter::RawFile {
            reader: BufReader::new(file),
            frame_bytes,
            single_frame,
            done: false,
        },
        dims: (w, h),
        total,
    })
}

fn open_pipe_input(args: &PipeArgs, single_frame: bool) -> Result<OpenedPipe, CliError> {
    let fps = args.fps.clamp(1, 240);
    if let Some(raw_path) = args.input_raw.as_deref() {
        return open_raw_pipe_input(raw_path, args, single_frame);
    }
    let Some(input) = args.input.as_deref().filter(|p| p.as_os_str() != "-") else {
        let (Some(w), Some(h)) = (args.width, args.height) else {
            return Err(CliError::Usage(
                "reading raw frames from stdin requires --width and --height".to_owned(),
            ));
        };
        let frame_bytes = (w as usize) * (h as usize) * args.format.bytes_per_pixel();
        return Ok(OpenedPipe {
            frames: PipeFrameIter::Stdin(PipeStdinReader::spawn(frame_bytes, single_frame)),
            dims: (w, h),
            total: single_frame.then_some(1),
        });
    };
    if !matches!(args.format, PipeFormat::Rgba8Srgb) {
        return Err(CliError::Usage(
            "--pixel-format rgba16f is only supported when reading raw frames from stdin"
                .to_owned(),
        ));
    }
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
    let is_png = args
        .out
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("png"));
    let OpenedPipe {
        frames: mut input_iter,
        dims,
        total: planned_total,
    } = open_pipe_input(args, is_png)?;
    let fps = args.fps as f32;
    let mut overlay_feed = args
        .overlay
        .as_deref()
        .map(|p| OverlayFeed::open(p, fps))
        .transpose()?;

    if is_png {
        let mut engine = PipeEngine::new(
            GpuContext::new()?,
            PipeConfig {
                width: dims.0,
                height: dims.1,
                format: args.format,
                finish: args.finish,
                chromatic_aberration: args.chromatic_aberration,
            },
        )?;
        if let Some(ov) = &mut overlay_feed
            && let Some(frame) = ov.next_frame(0.0)?
        {
            engine.update_overlay_rgba(frame.rgba, frame.dims)?;
        }
        let Some(frame_bytes) = input_iter.next_rgba()? else {
            return Err(CliError::Usage(
                "no RGBA frames received by pipe".to_owned(),
            ));
        };
        let finished = engine.render_rgba(0, &frame_bytes)?;
        input_iter.recycle(frame_bytes);
        ensure_parent_dir(&args.out)?;
        let img = RgbaImage::from_raw(dims.0, dims.1, finished)
            .ok_or_else(|| CliError::Usage("rendered RGBA buffer size mismatch".to_owned()))?;
        save_png_fast(&img, &args.out)?;
        if args.json {
            println!(
                "{}",
                serde_json::json!({
                    "event": "still",
                    "out": args.out,
                    "width": dims.0,
                    "height": dims.1,
                    "elapsed_ms": t0.elapsed().as_millis(),
                })
            );
        }
        return Ok(());
    }

    let can_pack_yuv =
        dims.0 >= 32 && dims.1 >= 32 && dims.0.is_multiple_of(8) && dims.1.is_multiple_of(2);
    let yuv_fmt = args.encode.yuv_format();
    let (ff_res, gpu_res) = std::thread::scope(|s| {
        let gpu_handle = s.spawn(GpuContext::new);
        let ff_res = spawn_ffmpeg(
            &args.out,
            Video {
                dims,
                fps: args.fps,
                encode: args.encode,
                yuv_input: can_pack_yuv,
                audio: Mix {
                    bed: args.audio.as_deref(),
                    scene: None,
                },
            },
        );
        let gpu_res = gpu_handle
            .join()
            .unwrap_or_else(|_| Err(LensError::NoAdapter));
        (ff_res, gpu_res)
    });
    let mut ff = ff_res?;

    let mut engine = match gpu_res.and_then(|gpu| {
        PipeEngine::new(
            gpu,
            PipeConfig {
                width: dims.0,
                height: dims.1,
                format: args.format,
                finish: args.finish,
                chromatic_aberration: args.chromatic_aberration,
            },
        )
    }) {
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

    let mut progress = Progress {
        json: args.json,
        start: t0,
        total: planned_total,
        sink: None,
    };
    let mut frame_count = 0_u32;
    if engine.can_pack_yuv() && can_pack_yuv {
        let mut read_err: Option<CliError> = None;
        let recycle_ref = &input_iter;
        let stream_items = std::iter::from_fn(|| match recycle_ref {
            PipeFrameIter::Stdin(reader) => match reader.next_frame() {
                Ok(Some(buf)) => {
                    let idx = frame_count;
                    frame_count += 1;
                    Some((idx, std::cell::RefCell::new(Some(buf))))
                }
                Ok(None) => None,
                Err(err) => {
                    read_err = Some(err);
                    None
                }
            },
            PipeFrameIter::RawFile { .. }
            | PipeFrameIter::Sequence { .. }
            | PipeFrameIter::Video { .. } => None,
        });
        if matches!(input_iter, PipeFrameIter::Stdin(_)) {
            pipe_yuv(&mut ff, dims, &mut progress, |on_frame| {
                engine.render_stream_yuv_with(
                    stream_items,
                    yuv_fmt,
                    |updater, (idx, cell)| {
                        let buf = cell.borrow_mut().take().unwrap_or_default();
                        let res = updater.upload_frame(&buf);
                        recycle_ref.recycle(buf);
                        res?;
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
        } else {
            let file_items = std::iter::from_fn(|| match input_iter.next_rgba() {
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
            pipe_yuv(&mut ff, dims, &mut progress, |on_frame| {
                engine.render_stream_yuv_with(
                    file_items,
                    yuv_fmt,
                    |updater, (idx, frame_bytes)| {
                        updater.upload_frame(frame_bytes)?;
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
        }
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
            input_iter.recycle(rgba);
            write_rgb24(&finished, &mut rgb_scratch, &mut writer)?;
            progress.update(idx, frame_count);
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
    if let Some(expected) = args.expected_frames
        && frame_count != expected
    {
        drop(ff.kill());
        drop(ff.wait());
        return Err(CliError::Usage(format!(
            "pipe received {frame_count} frames, expected {expected}"
        )));
    }
    let status = ff.wait()?;
    if !status.success() {
        return Err(CliError::Usage(format!("ffmpeg exited with {status}")));
    }
    if let Some(web_path) = &args.web_out {
        transcode_web_mp4(&args.out, web_path)?;
        eprintln!("wrote web copy -> {}", web_path.display());
    }
    if args.qc {
        let config = VideoQcConfig {
            expected_frames: Some(frame_count),
            expected_fps: Some(args.fps),
            ..VideoQcConfig::default()
        };
        let report = verify_video(&args.out, &config)?;
        print_qc(&report, args.json)?;
    }
    progress.finish(&args.out, frame_count);
    Ok(())
}

#[derive(clap::Args)]
struct QcArgs {
    video: PathBuf,
    #[arg(long)]
    json: bool,
    /// Match timing, intended cuts and audio against a film project.
    #[arg(long, conflicts_with_all=["shots","stage","expected_fps","expected_frames"])]
    film: Option<PathBuf>,
    #[arg(long, conflicts_with = "stage")]
    shots: Option<PathBuf>,
    #[arg(long)]
    stage: Option<PathBuf>,
    #[arg(long)]
    expected_frames: Option<u32>,
    #[arg(long)]
    expected_fps: Option<u32>,
    #[arg(long)]
    contact_sheet: Option<PathBuf>,
}

fn cmd_qc(args: QcArgs) -> Result<(), CliError> {
    let QcArgs {
        video,
        shots,
        stage,
        film,
        expected_frames,
        expected_fps,
        contact_sheet,
        json,
    } = args;
    if let Some(path) = film {
        return project::run(&serde_json::json!({
            "action":"qc","path":path,"video":video,"contact_sheet":contact_sheet,"json":json
        }));
    }
    let mut cfg = VideoQcConfig {
        expected_frames,
        expected_fps,
        contact_sheet_out: contact_sheet,
        ..Default::default()
    };
    if let Some(sp) = shots {
        let tl = load_timeline(&sp)?;
        cfg.expected_frames = Some(tl.total_frames());
        cfg.expected_fps = Some(tl.spec().fps);
        cfg.planned_cuts = tl.cut_frames().to_vec();
    } else if let Some(st_path) = stage {
        let st = Stage::load(&st_path)?;
        cfg.expected_frames = Some(st.total_frames());
        cfg.expected_fps = Some(st.fps);
        cfg.planned_cuts = st.cuts;
    }
    print_qc(&verify_video(&video, &cfg)?, json)
}

fn print_qc(report: &understudy_build_qc::VideoQcReport, json: bool) -> Result<(), CliError> {
    if json {
        println!("{}", serde_json::json!({"event":"qc","report":report}));
    } else {
        println!("{}", serde_json::to_string_pretty(report)?);
    }
    if !report.passed {
        return Err(CliError::Usage(format!(
            "QC failed: {}",
            report.failures.join("; ")
        )));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use understudy_build_optics::CompanionSpec;

    fn make_shot(name: &str, duration_sec: f32, clamp_to_screen: bool) -> ShotSpec {
        ShotSpec {
            name: name.to_owned(),
            move_label: "Still".to_owned(),
            duration_sec,
            aim_u: ParamCurve::Const(0.0),
            aim_v: ParamCurve::Const(0.0),
            focus_u: ParamCurve::Const(0.0),
            focus_v: ParamCurve::Const(0.0),
            yaw_deg: ParamCurve::Const(0.0),
            pitch_deg: None,
            dist_scale: ParamCurve::Const(0.96),
            dist_in_screen_heights: None,
            f_number: ParamCurve::Const(2.8),
            scroll_pt: ParamCurve::Const(0.0),
            roll_deg: ParamCurve::Const(0.0),
            easing: EasingKind::Linear,
            rack_window: None,
            align_top: false,
            clamp_to_screen,
            pointer: None,
            spotlight: None,
        }
    }

    fn make_timeline(shots: Vec<ShotSpec>, companion: Option<CompanionSpec>) -> Timeline {
        Timeline::build(ShotList {
            device: DeviceId::MacbookPro14,
            width: 1920,
            height: 1080,
            fps: 30,
            vfov_deg: 36.0,
            lid_tilt_deg: None,
            page_height_pt: 2578.0,
            include_chrome: true,
            domain: None,
            theme: ThemeMode::Dark,
            hdri_rot_rad: 3.65,
            hdri_exposure: 0.68,
            glare: 0.09,
            screen_brightness: 0.94,
            handheld: HandheldSpec::default(),
            page_image: None,
            page_fps: None,
            page_loop: false,
            page_start_sec: 0.0,
            hdri_path: None,
            companion,
            shots,
        })
        .unwrap()
    }

    #[test]
    fn sheet_cli_parses_defaults_and_overrides() {
        let parsed =
            Cli::try_parse_from(["studio", "sheet", "a.png", "b.png", "-o", "out.png"]).unwrap();
        let Commands::Sheet {
            images,
            out,
            cols,
            tile_width,
            gap,
        } = parsed.command
        else {
            panic!("expected Sheet command");
        };
        assert_eq!(images, vec![PathBuf::from("a.png"), PathBuf::from("b.png")]);
        assert_eq!(out, PathBuf::from("out.png"));
        assert_eq!(cols, None);
        assert_eq!(tile_width, 720);
        assert_eq!(gap, 8);

        let custom = Cli::try_parse_from([
            "studio",
            "sheet",
            "a.png",
            "-o",
            "out.png",
            "--cols",
            "4",
            "--tile-width",
            "480",
            "--gap",
            "12",
        ])
        .unwrap();
        let Commands::Sheet {
            cols: custom_cols,
            tile_width: custom_tile_width,
            gap: custom_gap,
            ..
        } = custom.command
        else {
            panic!("expected Sheet command");
        };
        assert_eq!(custom_cols, Some(4));
        assert_eq!(custom_tile_width, 480);
        assert_eq!(custom_gap, 12);
    }

    #[test]
    fn default_sheet_cols_and_validation() {
        assert_eq!(default_sheet_cols(1), 1);
        assert_eq!(default_sheet_cols(2), 2);
        assert_eq!(default_sheet_cols(4), 2);
        assert_eq!(default_sheet_cols(5), 3);
        assert_eq!(default_sheet_cols(9), 3);

        let err = resolve_sheet_options(3, Some(0), 720, 8, "--cols").unwrap_err();
        assert!(matches!(err, CliError::Usage(_)));
    }

    #[test]
    fn sheet_command_tiles_mixed_aspect_images_in_parallel() {
        let dir = std::env::temp_dir().join(format!(
            "studio-sheet-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir_all(&dir).unwrap();

        let p1 = dir.join("wide.png");
        let p2 = dir.join("tall.png");
        let p3 = dir.join("wide2.png");
        let out = dir.join("nested/sheet.png");

        RgbaImage::from_pixel(160, 90, image::Rgba([40, 80, 120, 255]))
            .save(&p1)
            .unwrap();
        RgbaImage::from_pixel(90, 180, image::Rgba([220, 90, 50, 255]))
            .save(&p2)
            .unwrap();
        RgbaImage::from_pixel(160, 90, image::Rgba([70, 160, 90, 255]))
            .save(&p3)
            .unwrap();

        cmd_sheet(&[p1, p2, p3], &out, None, 160, 8).unwrap();

        let sheet = image::open(&out).unwrap().to_rgba8();
        // 3 images -> default 2 cols, 2 rows: (2*160 + 8) x (2*90 + 8) = 328 x 188.
        assert_eq!(sheet.dimensions(), (328, 188));
        assert_eq!(*sheet.get_pixel(0, 0), image::Rgba([40, 80, 120, 255]));
        // Portrait tile in col 1 (x = 168) is pillarboxed with #0a0a0c on its left/right edges.
        assert_eq!(*sheet.get_pixel(168, 45), image::Rgba([10, 10, 12, 255]));
        assert_eq!(
            *sheet.get_pixel(168 + 80, 45),
            image::Rgba([220, 90, 50, 255])
        );
        assert_eq!(*sheet.get_pixel(0, 98), image::Rgba([70, 160, 90, 255]));

        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn stage_cli_parses_contact_sheet_and_rejects_without_at() {
        let parsed = Cli::try_parse_from([
            "studio",
            "stage",
            "scene.json",
            "--at",
            "0,1.5",
            "--contact-sheet",
            "sheet.png",
            "--sheet-cols",
            "2",
            "--sheet-tile-width",
            "640",
        ])
        .unwrap();
        let Commands::Stage {
            at,
            contact_sheet,
            sheet_cols,
            sheet_tile_width,
            ..
        } = parsed.command
        else {
            panic!("expected Stage command");
        };
        assert_eq!(at, vec![0.0, 1.5]);
        assert_eq!(contact_sheet, Some(PathBuf::from("sheet.png")));
        assert_eq!(sheet_cols, Some(2));
        assert_eq!(sheet_tile_width, 640);

        let no_at = StageArgs {
            watch: false,
            json: false,
            selection: Selection::default(),
            stage: PathBuf::from("scene.json"),
            at: Vec::new(),
            frames_dir: None,
            contact_sheet: Some(PathBuf::from("sheet.png")),
            sheet_cols: None,
            sheet_tile_width: 720,
            out: Some(PathBuf::from("film.mp4")),
            audio: None,
            motion: None,
            overlay: None,
            scale: 1.0,
            svg_scale: 2.0,
            finish: Finish {
                grain_strength: 0.01,
                halation: 0.0,
                vignette: 0.05,
                tone: Tone::Neutral,
            },
            encode: Encode {
                encoder: CliEncoder::X264,
                preset: CliPreset::Slow,
                crf: 14,
            },
        };
        let err = validate_stage_args(&no_at).unwrap_err();
        assert!(matches!(err, CliError::Usage(msg) if msg.contains("--at")));
    }

    #[test]
    fn preview_cli_parses_finish_and_companion_flags() {
        let defaults =
            Cli::try_parse_from(["studio", "preview", "shots.json", "-o", "sheet.png"]).unwrap();
        let Commands::Preview {
            finish,
            companion_device,
            companion_page,
            ..
        } = defaults.command
        else {
            panic!("expected Preview command");
        };
        assert_eq!(finish, CliFinish::SpaceBlack);
        assert_eq!(companion_device, None);
        assert_eq!(companion_page, None);

        let custom = Cli::try_parse_from([
            "studio",
            "preview",
            "shots.json",
            "-o",
            "sheet.png",
            "--finish",
            "silver",
            "--companion-device",
            "iphone-18-pro",
            "--companion-page",
            "mobile.png",
        ])
        .unwrap();
        let Commands::Preview {
            finish: custom_finish,
            companion_device: custom_comp_dev,
            companion_page: custom_comp_page,
            ..
        } = custom.command
        else {
            panic!("expected Preview command");
        };
        assert_eq!(custom_finish, CliFinish::Silver);
        assert_eq!(custom_comp_dev.as_deref(), Some("iphone-18-pro"));
        assert_eq!(custom_comp_page, Some(PathBuf::from("mobile.png")));
    }

    #[test]
    fn preview_samples_deduplicates_single_frame_shots() {
        let tl = make_timeline(
            vec![
                make_shot("still-1", 1.0 / 30.0, true),
                make_shot("move-2", 1.0, true),
                make_shot("still-3", 0.01, false),
            ],
            None,
        );
        let samples = preview_samples_for_timeline(&tl);
        assert_eq!(
            samples,
            vec![
                PreviewSample {
                    shot_index: 0,
                    frame_index: 0,
                    label: "still",
                    file_name: "shot-1.png".to_owned(),
                },
                PreviewSample {
                    shot_index: 1,
                    frame_index: 1,
                    label: "start",
                    file_name: "shot-2-start.png".to_owned(),
                },
                PreviewSample {
                    shot_index: 1,
                    frame_index: 30,
                    label: "end",
                    file_name: "shot-2-end.png".to_owned(),
                },
                PreviewSample {
                    shot_index: 2,
                    frame_index: 31,
                    label: "still",
                    file_name: "shot-3.png".to_owned(),
                },
            ]
        );
    }

    #[test]
    fn timeline_chassis_detection_honors_companion_sources() {
        let clamped = make_timeline(vec![make_shot("s1", 1.0, true)], None);
        assert!(!timeline_needs_chassis(&clamped, None, None));
        assert!(timeline_needs_chassis(
            &clamped,
            None,
            Some("iphone-18-pro")
        ));

        let with_spec_companion = make_timeline(
            vec![make_shot("s1", 1.0, true)],
            Some(CompanionSpec {
                device: DeviceId::Iphone18Pro,
                page_image: None,
                offset_m: None,
                yaw_deg: -16.0,
                tilt_deg: 8.0,
            }),
        );
        assert!(timeline_needs_chassis(&with_spec_companion, None, None));
    }

    #[test]
    fn photo_cli_qc_flag_and_evaluation() {
        let parsed = Cli::try_parse_from([
            "studio", "photo", "--page", "p.png", "-o", "out.png", "--qc",
        ])
        .unwrap();
        let Commands::Photo { qc, .. } = parsed.command else {
            panic!("expected Photo command");
        };
        assert!(qc);

        // High-contrast dark frame with clean borders passes both clamped and unclamped QC.
        let mut clean = RgbaImage::from_pixel(200, 120, image::Rgba([22, 22, 24, 255]));
        for y in 40..60 {
            for x in 40..160 {
                clean.put_pixel(x, y, image::Rgba([230, 230, 230, 255]));
            }
        }
        assert!(evaluate_photo_qc(&clean, ThemeMode::Dark, true).passed);
        assert!(evaluate_photo_qc(&clean, ThemeMode::Dark, false).passed);

        // Bright corner leak fails when clamped, passes when unclamped.
        let mut leaked = clean;
        for y in 0..10 {
            for x in 0..12 {
                leaked.put_pixel(x, y, image::Rgba([235, 230, 225, 255]));
            }
        }
        let clamped_res = evaluate_photo_qc(&leaked, ThemeMode::Dark, true);
        assert!(!clamped_res.screen_fill.passed);
        assert!(clamped_res.legibility.passed);
        assert!(!clamped_res.passed);
        assert!(evaluate_photo_qc(&leaked, ThemeMode::Dark, false).passed);

        // Flat low-contrast frame fails legibility regardless of clamping.
        let flat = RgbaImage::from_pixel(200, 120, image::Rgba([30, 30, 30, 255]));
        assert!(!evaluate_photo_qc(&flat, ThemeMode::Dark, false).passed);
    }
}
