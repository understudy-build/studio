//! Inspect resolved timelines and their file dependencies without initializing a GPU.

use std::{
    fs,
    path::{Path, PathBuf},
};

use serde_json::{Value, json};
use understudy_build_optics::Timeline;
use understudy_build_stage::{
    DynamicMedia, Fill, MediaKind, MediaOptions, Overlay, Stage, classify_media_path,
};

use crate::CliError;

#[derive(Default)]
struct Sources<'a> {
    cwd: Option<&'a Path>,
    paths: Vec<PathBuf>,
    media: Vec<Value>,
    warnings: Vec<String>,
}

impl Sources<'_> {
    fn resolve(&self, path: &Path) -> PathBuf {
        if path.is_absolute() {
            path.to_path_buf()
        } else {
            self.cwd
                .map_or_else(|| path.to_path_buf(), |c| c.join(path))
        }
    }

    fn file(&mut self, path: PathBuf) {
        let actual = self.resolve(&path);
        if !actual.exists() {
            self.warnings
                .push(format!("missing file {}", path.display()));
        }
        self.paths.push(path);
    }

    fn media(&mut self, path: PathBuf, timing: Timing) {
        let actual = self.resolve(&path);
        let kind = classify_media_path(&actual);
        if kind == MediaKind::Static {
            self.file(path);
            return;
        }
        match DynamicMedia::open(&actual, timing.options, timing.fps as f32) {
            Ok(media) => {
                let (width, height) = media.dimensions();
                self.media.push(json!({
                    "path": path, "width": width, "height": height,
                    "fps": media.fps(), "frames": media.frame_count(),
                    "duration_sec": media.duration_sec(), "from": timing.from,
                    "start_sec": timing.options.start_sec, "loop": timing.options.looping,
                }));
            }
            Err(err) => self.warnings.push(format!("{}: {err}", path.display())),
        }
        self.paths.push(path);
    }
}

#[derive(Clone, Copy)]
struct Timing {
    from: f32,
    options: MediaOptions,
    fps: u32,
}

fn shots(tl: &Timeline, base: &Path, cwd: Option<&Path>) -> Value {
    let spec = tl.spec();
    let mut sources = Sources {
        cwd,
        warnings: tl.warnings(),
        ..Sources::default()
    };
    if let Some(page) = &spec.page_image {
        sources.media(
            base.join(page),
            Timing {
                from: 0.0,
                options: MediaOptions {
                    fps: spec.page_fps,
                    looping: spec.page_loop,
                    start_sec: spec.page_start_sec,
                },
                fps: spec.fps,
            },
        );
    } else {
        sources.warnings.push("pass --page at render time".into());
    }
    if let Some(hdri) = &spec.hdri_path {
        sources.file(base.join(hdri));
    }
    if let Some(page) = spec.companion.as_ref().and_then(|c| c.page_image.as_ref()) {
        sources.media(
            base.join(page),
            Timing {
                from: 0.0,
                options: MediaOptions::default(),
                fps: spec.fps,
            },
        );
    }
    json!({
        "version": 1, "kind": "shots", "width": spec.width, "height": spec.height, "fps": spec.fps,
        "duration_sec": tl.duration_sec(), "frames": tl.total_frames(), "device": tl.device().id.slug(),
        "cuts": tl.cut_frames(), "shots": tl.spans(), "assets": sources.paths,
        "media": sources.media, "warnings": sources.warnings,
    })
}

fn inputs(stage: &Stage, base: &Path) -> Vec<(PathBuf, Option<Timing>)> {
    let mut paths = Vec::new();
    let fps = stage.fps;
    for surface in &stage.surfaces {
        if let Fill::Textures { textures } = &surface.fill {
            for texture in textures {
                paths.push((
                    base.join(&texture.src),
                    Some(Timing {
                        fps,
                        from: texture.from,
                        options: MediaOptions {
                            fps: texture.fps,
                            looping: texture.looping,
                            start_sec: texture.start_sec,
                        },
                    }),
                ));
                if let Some(detail) = &texture.detail {
                    paths.push((base.join(&detail.src), None));
                }
            }
        }
    }
    for overlay in &stage.overlay {
        match overlay {
            Overlay::Image { src, .. } => paths.push((base.join(src), None)),
            Overlay::Layer {
                src,
                from,
                fps: rate,
                looping,
                start_sec,
                ..
            } => paths.push((
                base.join(src),
                Some(Timing {
                    fps,
                    from: *from,
                    options: MediaOptions {
                        fps: *rate,
                        looping: *looping,
                        start_sec: *start_sec,
                    },
                }),
            )),
            Overlay::Text(_)
            | Overlay::Rect { .. }
            | Overlay::Cursor(_)
            | Overlay::Ripple { .. }
            | Overlay::Spotlight(_) => {}
        }
    }
    paths.extend(stage.fonts.iter().map(|font| (base.join(font), None)));
    if let Some(shader) = &stage.shader {
        paths.push((base.join(&shader.src), None));
    }
    paths
}

pub(super) fn dependencies(stage: &Stage, base: &Path) -> Vec<PathBuf> {
    inputs(stage, base)
        .into_iter()
        .map(|(path, _)| path)
        .collect()
}

fn stage_report(stage: &Stage, base: &Path, cwd: Option<&Path>) -> Value {
    let fps = stage.fps;
    let mut sources = Sources {
        cwd,
        ..Sources::default()
    };
    for (path, timing) in inputs(stage, base) {
        if let Some(timing) = timing {
            sources.media(path, timing);
        } else {
            sources.file(path);
        }
    }
    let families: Vec<_> = stage
        .overlay
        .iter()
        .filter_map(|overlay| {
            if let Overlay::Text(text) = overlay {
                Some(&text.font.family)
            } else {
                None
            }
        })
        .collect();
    let audio: Vec<_> = stage
        .audio
        .iter()
        .map(|clip| {
            sources.file(base.join(&clip.src));
            json!({
                "src": clip.src, "at": clip.at, "duration_sec": clip.duration_sec,
                "loop": clip.looping, "start_sec": clip.start_sec, "volume": clip.volume,
                "fade_in_sec": clip.fade_in_sec, "fade_out_sec": clip.fade_out_sec,
            })
        })
        .collect();
    sources.paths.sort();
    sources.paths.dedup();
    if !stage.width.is_multiple_of(8) || !stage.height.is_multiple_of(2) {
        sources
            .warnings
            .push("MP4 needs a width divisible by 8 and an even height".into());
    }
    let surfaces: Vec<_> = stage.surfaces.iter().map(|s| &s.name).collect();
    json!({
        "version": 1, "kind": "stage", "cuts": stage.cuts, "width": stage.width, "height": stage.height, "fps": fps,
        "duration_sec": f64::from(stage.total_frames()) / f64::from(fps), "frames": stage.total_frames(),
        "surfaces": surfaces, "audio": audio, "assets": sources.paths, "media": sources.media,
        "fonts": stage.fonts, "font_families": families, "warnings": sources.warnings,
    })
}

pub(super) fn inspect_non_film(
    path: &Path,
    cwd: Option<&Path>,
    json: bool,
) -> Result<String, CliError> {
    use std::fmt::Write as _;
    let base = path.parent().unwrap_or_else(|| Path::new("."));
    let actual_path = if path.is_absolute() {
        path.to_path_buf()
    } else {
        cwd.map_or_else(|| path.to_path_buf(), |c| c.join(path))
    };
    let data: Value = serde_json::from_slice(&fs::read(&actual_path)?)?;
    let report = match (data.get("shots"), data.get("surfaces")) {
        (Some(_), None) => shots(&Timeline::build(serde_json::from_value(data)?)?, base, cwd),
        (None, Some(_)) => {
            let stage: Stage = serde_json::from_value(data)?;
            stage.validate()?;
            stage_report(&stage, base, cwd)
        }
        _ => {
            return Err(CliError::Usage(
                "expected either a shot list or a stage".into(),
            ));
        }
    };
    let mut out = String::new();
    if json {
        writeln!(out, "{report}").map_err(|e| CliError::Usage(e.to_string()))?;
    } else {
        writeln!(
            out,
            "{}x{} @ {} fps, {} frames ({}s)",
            report["width"],
            report["height"],
            report["fps"],
            report["frames"],
            report["duration_sec"]
        )
        .map_err(|e| CliError::Usage(e.to_string()))?;
        for key in [
            "device",
            "shots",
            "cuts",
            "surfaces",
            "assets",
            "media",
            "audio",
            "fonts",
            "font_families",
            "warnings",
        ] {
            if let Some(value) = report.get(key) {
                writeln!(out, "{key}: {value}").map_err(|e| CliError::Usage(e.to_string()))?;
            }
        }
    }
    Ok(out)
}

pub(super) fn inspect(path: &Path, json: bool) -> Result<(), CliError> {
    let data: Value = serde_json::from_slice(&fs::read(path)?)?;
    if data.get("scenes").is_some() {
        return crate::project::run(&json!({"action":"inspect","path":path,"json":json}));
    }
    print!("{}", inspect_non_film(path, None, json)?);
    Ok(())
}
