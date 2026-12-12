//! Mix in absolute stage time before trimming the requested excerpt.

use std::{path::Path, process::Command};
use understudy_build_stage::Clip;

use crate::CliError;

#[derive(Default)]
pub(super) struct Mix<'a> {
    pub bed: Option<&'a Path>,
    pub scene: Option<SceneAudio<'a>>,
}

pub(super) struct SceneAudio<'a> {
    pub clips: &'a [Clip],
    pub base: &'a Path,
    pub offset: f64,
}

impl Mix<'_> {
    pub(super) fn attach(&self, cmd: &mut Command) -> Result<(), CliError> {
        let mut chains = Vec::new();
        if let Some(path) = self.bed {
            input(cmd, path)?;
            chains.push("[1:a:0]asetpts=PTS-STARTPTS".to_owned());
        }
        if let Some(scene) = &self.scene {
            for clip in scene.clips {
                if clip.looping {
                    cmd.args(["-stream_loop", "-1"]);
                }
                input(cmd, &scene.base.join(&clip.src))?;
                chains.push(filters(clip, chains.len() + 1));
            }
        }
        if chains.is_empty() {
            return Ok(());
        }
        let inputs = chains.len();
        let mut mix = String::new();
        for (i, chain) in chains.iter_mut().enumerate() {
            let label = format!("[s{i}]");
            chain.push_str(&label);
            mix.push_str(&label);
        }
        let offset = self.scene.as_ref().map_or(0.0, |s| s.offset);
        // Padding the mix lets the picture end the mux even after every sound has ended.
        chains.push(format!("{mix}amix=inputs={inputs}:normalize=0,apad,atrim=start={offset:.9},asetpts=PTS-STARTPTS[sound]"));
        cmd.args([
            "-filter_complex",
            &chains.join(";"),
            "-map",
            "0:v:0",
            "-map",
            "[sound]",
            "-c:a",
            "aac",
            "-b:a",
            "192k",
            "-shortest",
        ]);
        Ok(())
    }
}

fn input(cmd: &mut Command, path: &Path) -> Result<(), CliError> {
    if !path.is_file() {
        return Err(CliError::Usage(format!(
            "missing audio file {}",
            path.display()
        )));
    }
    cmd.arg("-i").arg(path);
    Ok(())
}

fn filters(clip: &Clip, input: usize) -> String {
    let mut filters = vec![
        format!("[{input}:a:0]atrim=start={:.9}", clip.start_sec),
        "asetpts=PTS-STARTPTS".into(),
    ];
    if let Some(duration) = clip.duration_sec {
        filters.push(format!("atrim=duration={duration:.9}"));
        if clip.fade_out_sec > 0.0 {
            filters.push(format!(
                "afade=t=out:st={:.9}:d={:.9}",
                duration - clip.fade_out_sec,
                clip.fade_out_sec
            ));
        }
    }
    if clip.fade_in_sec > 0.0 {
        filters.push(format!("afade=t=in:d={:.9}", clip.fade_in_sec));
    }
    filters.push(format!(
        "volume={},adelay={:.6}:all=1",
        clip.volume,
        clip.at * 1000.0
    ));
    filters.join(",")
}
