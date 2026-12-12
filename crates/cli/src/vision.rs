//! Evaluate the same frame the GPU gets, then choose evidence by event and motion.

mod analysis;
mod explain;
mod plan;
mod sheet;

use clap::Args;
use serde::Serialize;
use serde_json::json;
use std::path::{Path, PathBuf};
use understudy_build_stage::{Assets, Frame, MotionTrack, Stage};

use crate::{CliError, load_motion_track};

#[derive(Args, Serialize)]
pub(super) struct ReviewArgs {
    /// Stage JSON or authored film.
    pub(super) path: PathBuf,
    /// Inspect one named scene in a film.
    #[arg(long)]
    pub(super) scene: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    edits: crate::project::Edits,
    /// Path to a per-frame camera or surface override stream.
    #[arg(long)]
    pub(super) motion: Option<PathBuf>,
    /// Prioritize extra scene-local frame numbers, separated by commas.
    #[arg(long, value_delimiter = ',')]
    cue: Vec<u32>,
    /// Prefix frame captions with a short name (defaults to the scene name in a film).
    #[arg(long)]
    label: Option<String>,
    /// Annotated contact sheet (defaults to review/sheet.png by the stage).
    #[arg(short, long)]
    pub(super) out: Option<PathBuf>,
    /// Maximum number of frames in the sheet. All clicks are checked independently.
    #[arg(long, default_value_t=16, value_parser=clap::value_parser!(u32).range(1..=64))]
    pub(super) limit: u32,
    /// Check the timeline without opening a GPU or writing a sheet.
    #[arg(long, conflicts_with = "out")]
    pub(super) report_only: bool,
    /// Return a nonzero status after writing the evidence if any checks failed.
    #[arg(long)]
    pub(super) strict: bool,
    #[arg(long)]
    pub(super) json: bool,
}

#[derive(Args, Serialize)]
pub(super) struct ExplainArgs {
    /// Stage JSON or authored film.
    pub(super) path: PathBuf,
    /// Inspect one named scene in a film.
    #[arg(long)]
    pub(super) scene: Option<String>,
    /// Absolute zero-based frame number.
    #[arg(long, required_unless_present = "mark", conflicts_with = "mark")]
    pub(super) frame: Option<u32>,
    /// Resolve a named mark in an authored film.
    #[arg(long)]
    pub(super) mark: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    edits: crate::project::Edits,
    /// Path to a per-frame camera or surface override stream.
    #[arg(long)]
    pub(super) motion: Option<PathBuf>,
    #[arg(long)]
    pub(super) json: bool,
}

struct Scene {
    path: PathBuf,
    motion_path: Option<PathBuf>,
    stage: Stage,
    assets: Assets,
    motion: Option<MotionTrack>,
    audio: Vec<analysis::Sound>,
}

impl Scene {
    fn new(path: PathBuf, motion_path: Option<PathBuf>) -> Result<Self, CliError> {
        let stage = Stage::load(&path)?;
        let base = path.parent().unwrap_or_else(|| Path::new("."));
        if stage.width > 8192
            || stage.height > 8192
            || u64::from(stage.width) * u64::from(stage.height) > 36_000_000
        {
            return Err(CliError::Usage(
                "review supports up to 36 megapixels with no side longer than 8192".into(),
            ));
        }
        let motion = load_motion_track(motion_path.as_deref(), &stage)?;
        let (assets, audio) = std::thread::scope(|scope| {
            let audio = scope.spawn(|| analysis::sounds(&stage, base));
            let assets = stage.prepare(base, 2.0)?;
            let audio = audio.join().map_err(|panic| {
                CliError::Usage(format!("audio probe thread panicked: {panic:?}"))
            })?;
            Ok::<_, CliError>((assets, audio))
        })?;
        Ok(Self {
            path,
            motion_path,
            stage,
            assets,
            motion,
            audio,
        })
    }

    fn frame(&self, index: u32) -> Frame {
        self.stage.frame_with_override(
            index,
            &self.assets,
            self.motion.as_ref().and_then(|m| m.for_frame(index)),
        )
    }
}

fn check_scene(film_options: bool) -> Result<(), CliError> {
    if film_options {
        return Err(CliError::Usage(
            "--scene, --retime and --aspect require an authored film".into(),
        ));
    }
    Ok(())
}

pub(super) fn explain(args: ExplainArgs) -> Result<(), CliError> {
    check_scene(args.scene.is_some() || args.edits.requested())?;
    let frame = args.frame.ok_or_else(|| {
        CliError::Usage("--mark requires an authored film. Use --frame for stages".into())
    })?;
    let scene = Scene::new(args.path, args.motion)?;
    if frame >= scene.stage.total_frames() {
        return Err(CliError::Usage(format!(
            "frame {} outside 0..{}",
            frame,
            scene.stage.total_frames()
        )));
    }
    let report = explain::describe(&scene, frame);
    if args.json {
        println!("{report}");
    } else {
        println!("{}", serde_json::to_string_pretty(&report)?);
    }
    Ok(())
}

pub(super) fn review(args: ReviewArgs) -> Result<(), CliError> {
    check_scene(args.scene.is_some() || args.edits.requested())?;
    let scene = Scene::new(args.path, args.motion)?;
    let diagnostics = analysis::diagnose(&scene, None);
    let mut plan = plan::Plan::build(&scene);
    for frame in args.cue {
        if frame >= scene.stage.total_frames() {
            return Err(CliError::Usage(format!("cue {frame} outside the scene")));
        }
        plan.cue(frame);
    }
    for issue in &diagnostics {
        plan.problem(issue.frame);
    }
    let samples = plan.select(args.limit);
    let output = if args.report_only {
        None
    } else {
        let path = args
            .out
            .unwrap_or_else(|| scene.path.with_file_name("review").join("sheet.png"));
        sheet::save(
            &scene,
            &sheet::Output {
                path: &path,
                samples: &samples,
                label: args.label.as_deref(),
            },
        )?;
        Some(path)
    };
    let passed = diagnostics.is_empty();
    if args.json {
        let frames: Vec<_> = samples.iter().map(|s| s.frame).collect();
        let report = json!({"version":1,"passed":passed,"output":output,"frames":frames,"samples":samples,
             "fps": scene.stage.fps,"total_frames":scene.stage.total_frames(),"diagnostics":diagnostics});
        println!("{report}");
    } else {
        for issue in &diagnostics {
            println!("frame {}  {}  {}", issue.frame, issue.code, issue.message);
        }
        println!(
            "{} review frames, {} issues",
            samples.len(),
            diagnostics.len()
        );
        if let Some(path) = output {
            println!("{}", path.display());
        }
    }
    if args.strict && !passed {
        return Err(CliError::Usage(format!(
            "review found {} issues",
            diagnostics.len()
        )));
    }
    Ok(())
}
