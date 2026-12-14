//! Runtime probes, command discovery and machine-readable failures.
use std::io::{self, Write as _};
use std::process::Command;

use clap::CommandFactory as _;
use serde_json::{Value, json};

use crate::{Cli, CliError, GpuContext, StageError};

fn version(bin: &str, flag: &str) -> Option<String> {
    let output = Command::new(bin).arg(flag).output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8_lossy(&output.stdout)
        .lines()
        .next()
        .map(str::to_owned)
}

pub(super) fn doctor(json: bool) -> Result<(), CliError> {
    let node = version("node", "--version");
    let ffmpeg = version("ffmpeg", "-version");
    let ffprobe = version("ffprobe", "-version");
    let gpu = GpuContext::new().map(|_| ()).map_err(|e| e.to_string());
    let encoders = Command::new("ffmpeg")
        .args(["-hide_banner", "-encoders"])
        .output()
        .ok()
        .map_or_else(String::new, |p| {
            String::from_utf8_lossy(&p.stdout).into_owned()
        });
    let codecs: Vec<_> = ["libx264", "h264_videotoolbox", "aac", "ffv1"]
        .into_iter()
        .filter(|name| encoders.split_whitespace().any(|token| token == *name))
        .collect();
    let node_ready = node
        .as_deref()
        .and_then(|v| {
            v.trim_start_matches('v')
                .split('.')
                .next()?
                .parse::<u32>()
                .ok()
        })
        .is_some_and(|v| v >= 24);
    let native =
        gpu.is_ok() && ffmpeg.is_some() && ffprobe.is_some() && codecs.contains(&"libx264");
    let projects = native && node_ready && codecs.contains(&"aac") && codecs.contains(&"ffv1");
    let result = json!({
        "version":1,"native":native,"projects":projects,"gpu":gpu.is_ok(),"gpu_error":gpu.err(),
        "node":node,"ffmpeg":ffmpeg,"ffprobe":ffprobe,"encoders":codecs
    });
    if json {
        println!("{result}");
    } else {
        for (key, value) in result.as_object().into_iter().flatten() {
            if !value.is_null() {
                println!("{key}  {value}");
            }
        }
    }
    if native {
        Ok(())
    } else {
        Err(CliError::Usage(
            "native film export needs a working GPU, FFmpeg with libx264 and ffprobe".into(),
        ))
    }
}

fn describe(cmd: &clap::Command) -> Value {
    let args: Vec<_> = cmd
        .get_arguments()
        .filter(|arg| arg.get_id() != "help")
        .map(|arg| {
            let values: Vec<_> = arg
                .get_possible_values()
                .iter()
                .map(|v| v.get_name().to_owned())
                .collect();
            json!({
                "name":arg.get_id().as_str(),"flag":arg.get_long(),
                "required":arg.is_required_set(),"values":values,
                "help":arg.get_help().map(ToString::to_string)
            })
        })
        .collect();
    json!({
        "name":cmd.get_name(),"description":cmd.get_about().map(ToString::to_string),
        "arguments":args
    })
}

pub(super) fn capabilities(json: bool) -> Result<(), CliError> {
    let mut output = io::stdout().lock();
    let mut cli = Cli::command();
    cli.build();
    let commands: Vec<_> = cli
        .get_subcommands()
        .filter(|cmd| cmd.get_name() != "help" && !cmd.is_hide_set())
        .map(describe)
        .collect();
    let report = json!({
        "version":1,"studio":env!("CARGO_PKG_VERSION"),"commands":commands,
        "project":{
            "version":1,"runtime":"Node.js 24+",
            "styles":["editorial","precision","technical","documentary","kinetic"],
            "aspects":["landscape","portrait","square"],
            "cameras":["wide","macro","orbit"],
            "effects":["click","whoosh","chime","shutter","note"]
        },
        "events":["scene","done","error"],"surfaces":["color","image","video","sequence","obj","producer","shader"],
        "overlays":["text","rect","image","cursor","ripple","spotlight","layer"],
        "finish":["neutral","film"],"audio":["music","voice","effects"],
        "time":{"first_frame":0,"end":"exclusive","unit":"seconds"}
    });
    if json {
        writeln!(output, "{report}")?;
    } else {
        for cmd in &commands {
            writeln!(
                output,
                "{}  {}",
                cmd["name"].as_str().unwrap_or_default(),
                cmd["description"].as_str().unwrap_or_default()
            )?;
        }
    }
    Ok(())
}

pub(super) fn error(err: &CliError) -> Value {
    let (code, path) = match err {
        CliError::Device(_) => ("device", None),
        CliError::Optics(_) => ("shots", None),
        CliError::Chrome(_) => ("chrome", None),
        CliError::Lens(_) => ("gpu", None),
        CliError::Hdri(_) => ("hdri", None),
        CliError::Qc(_) => ("qc", None),
        CliError::Stage(StageError::InvalidAudio { index, .. }) => {
            ("invalid_audio", Some(format!("/audio/{index}")))
        }
        CliError::Stage(StageError::InvalidOverlay { index, .. }) => {
            ("invalid_overlay", Some(format!("/overlay/{index}")))
        }
        CliError::Stage(StageError::InvalidShader { .. } | StageError::Shader { .. }) => {
            ("invalid_shader", Some("/shader".to_owned()))
        }
        CliError::Stage(
            StageError::InvalidSurface { surface, .. } | StageError::UnorderedTextures { surface },
        ) => ("invalid_surface", Some(surface.clone())),
        CliError::Stage(
            StageError::EmptyTrack { track }
            | StageError::UnorderedKeys { track, .. }
            | StageError::InvalidTrackFps { track },
        ) => ("invalid_track", Some(track.clone())),
        CliError::Stage(StageError::Json(e)) | CliError::Json(e) => {
            ("invalid_json", Some(format!("{}:{}", e.line(), e.column())))
        }
        CliError::Stage(_) => ("invalid_stage", None),
        CliError::Media(_) => ("media", None),
        CliError::Image(_) => ("image", None),
        CliError::Io(_) => ("io", None),
        CliError::Usage(_) => ("usage", None),
        CliError::Reported => ("reported", None),
    };
    json!({"version":1,"event":"error","code":code,"path":path,"message":err.to_string()})
}
