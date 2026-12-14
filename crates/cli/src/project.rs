//! Run the optional authoring tools from this binary, even after cargo install.
use std::{
    fs,
    path::{Path, PathBuf},
    process::Command,
    time::SystemTime,
};

use clap::{Args, Subcommand};
use serde::Serialize;

use crate::CliError;

#[derive(Args, Serialize)]
pub(super) struct Edits {
    /// Recompose an authored film for a new frame.
    #[arg(long,value_parser=["portrait","square","landscape"])]
    aspect: Option<String>,
    /// Pass a named variation to the film's default export.
    #[arg(long)]
    variant: Option<String>,
    /// Retiming override for a trusted film, for example send.press=3.5.
    #[arg(long)]
    retime: Vec<String>,
}

impl Edits {
    pub(super) const fn requested(&self) -> bool {
        self.variant.is_some() || self.aspect.is_some() || !self.retime.is_empty()
    }
}

#[derive(Args, Serialize)]
pub(super) struct Export {
    /// Film JSON, stage JSON, or a trusted Node 24 `TypeScript` module.
    path: PathBuf,
    /// Render just this named scene.
    #[arg(long)]
    scene: Option<String>,
    #[command(flatten)]
    #[serde(flatten)]
    edits: Edits,
    /// Exact frame (relative to --scene when selected). Requires a PNG output.
    #[arg(long, requires="out", conflicts_with_all=["from","to"])]
    frame: Option<u32>,
    /// Exact still at a named cue (use --scene to disambiguate).
    #[arg(long, requires="out", conflicts_with_all=["from","to","frame"])]
    mark: Option<String>,
    /// Inclusive start and exclusive end of the requested excerpt.
    #[arg(long)]
    from: Option<u32>,
    #[arg(long)]
    to: Option<u32>,
    #[arg(short, long)]
    out: Option<PathBuf>,
    #[arg(long,value_parser=["x264","videotoolbox"])]
    encoder: Option<String>,
    /// Encoding profile for distribution or archival output.
    #[arg(long,value_parser=["share","master","social"])]
    preset: Option<String>,
    /// Stop on review errors before exporting and run QC before replacing the output.
    #[arg(long)]
    strict: bool,
    #[arg(long)]
    json: bool,
}

#[derive(Subcommand, Serialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub(super) enum Task {
    /// Quickly render a film with a smaller frame size and reusable scene cache.
    Draft(Export),
    /// Render a film, a scene, a still or a frame range. Reuse unchanged scenes.
    Export(Export),
    /// Turn a capture manifest, local still or video into an editable film.
    Ingest {
        path: PathBuf,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Freeze a self-contained film with local assets and a checksum manifest.
    Pack {
        path: PathBuf,
        #[command(flatten)]
        #[serde(flatten)]
        edits: Edits,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Verify a packed film and every asset against its manifest.
    Verify {
        path: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Compare scenes and timings. Add --out for a before/after contact sheet.
    Diff {
        before: PathBuf,
        /// Omit this file to compare the original with an edit such as --retime.
        #[arg(required_unless_present_any=["retime","aspect","variant"])]
        after: Option<PathBuf>,
        #[command(flatten)]
        #[serde(flatten)]
        edits: Edits,
        #[arg(short, long)]
        out: Option<PathBuf>,
        #[arg(long)]
        json: bool,
    },
    /// Compare named camera treatments with the same framing and subjects.
    Variants {
        path: PathBuf,
        #[arg(long, value_delimiter = ',', default_value = "wide,macro,orbit")]
        camera: Vec<String>,
        /// Show this mark, or the first mark in each scene by default.
        #[arg(long)]
        mark: Option<String>,
        #[command(flatten)]
        #[serde(flatten)]
        edits: Edits,
        #[arg(long)]
        scene: Option<String>,
        #[arg(short, long)]
        out: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Detect onsets and estimate tempo from a soundtrack.
    Beats {
        path: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Measure loudness, peak, silence and bass energy in an audio or video file.
    Sound {
        path: PathBuf,
        #[arg(long)]
        json: bool,
    },
    /// Serve Studio tools over standard input and output in a project directory.
    Mcp {
        #[arg(long, default_value = ".")]
        root: PathBuf,
        #[arg(long)]
        allow_scripts: bool,
    },
}

pub(super) fn is_film(path: &Path) -> bool {
    if authored(path) {
        return true;
    }
    fs::File::open(path)
        .ok()
        .and_then(|f| {
            serde_json::from_reader::<_, serde_json::Value>(std::io::BufReader::new(f)).ok()
        })
        .is_some_and(|v| v.get("scenes").is_some())
}

pub(super) fn authored(path: &Path) -> bool {
    path.extension()
        .is_some_and(|s| s == "ts" || s == "mjs" || s == "js")
}

const RUNTIME: &[(&str, &str)] = &[
    (
        "project.mjs",
        include_str!("../../../author/runtime/project.mjs"),
    ),
    (
        "files.mjs",
        include_str!("../../../author/runtime/files.mjs"),
    ),
    (
        "compare.mjs",
        include_str!("../../../author/runtime/compare.mjs"),
    ),
    ("mcp.mjs", include_str!("../../../author/runtime/mcp.mjs")),
    (
        "ingest.mjs",
        include_str!("../../../author/runtime/ingest.mjs"),
    ),
    (
        "model.mjs",
        include_str!("../../../author/runtime/model.mjs"),
    ),
    (
        "producer.mjs",
        include_str!("../../../author/runtime/producer.mjs"),
    ),
    (
        "worker.mjs",
        include_str!("../../../author/runtime/worker.mjs"),
    ),
    ("media.mjs", include_str!("../../../author/media.mjs")),
];

pub(super) fn extract_runtime(dir: &Path) -> Result<(), CliError> {
    fs::create_dir_all(dir)?;
    for (name, data) in RUNTIME {
        fs::write(dir.join(name), data)?;
    }
    Ok(())
}

pub(super) fn run(request: &serde_json::Value) -> Result<(), CliError> {
    let id = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap_or_default()
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("studio-{}-{id}", std::process::id()));
    let mut builder = fs::DirBuilder::new();
    #[cfg(unix)]
    {
        use std::os::unix::fs::DirBuilderExt as _;
        builder.mode(0o700)
    };
    builder.create(&dir)?;
    let result = launch(&dir, request);
    drop(fs::remove_dir_all(&dir));
    result
}

fn launch(dir: &Path, request: &serde_json::Value) -> Result<(), CliError> {
    extract_runtime(dir)?;
    fs::write(dir.join("request.json"), serde_json::to_vec(request)?)?;
    let status = Command::new("node")
        .arg(dir.join("project.mjs"))
        .env("STUDIO_VERSION", env!("CARGO_PKG_VERSION"))
        .env("STUDIO_BIN", std::env::current_exe()?)
        .status()
        .map_err(|e| CliError::Usage(format!("film projects require Node.js 24+ on PATH ({e})")))?;
    if status.success() {
        Ok(())
    } else {
        Err(CliError::Reported)
    }
}
