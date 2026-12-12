//! Diagnostics follow events, independent of the contact-sheet budget.

use std::{collections::HashMap, path::Path, process::Command};

use super::Scene;
use serde::Serialize;
use serde_json::Value;
use understudy_build_stage::{Click, Cursor, Frame, Overlay, Ray, Stage, Track};

#[derive(Debug, Clone, Copy)]
pub(super) enum Sound {
    Missing,
    Unreadable,
    ProbeFailed,
    Scheduled(Option<f64>),
}

fn duration(path: &Path) -> Sound {
    let Ok(input) = path.canonicalize() else {
        return Sound::Missing;
    };
    if !input.is_file() {
        return Sound::Missing;
    }
    let result = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-protocol_whitelist",
            "file",
            "-select_streams",
            "a:0",
            "-show_entries",
            "stream=codec_type,duration:format=duration",
            "-of",
            "json",
            "-i",
        ])
        .arg(input)
        .output();
    let Ok(out) = result else {
        return Sound::ProbeFailed;
    };
    let Some(value) = out
        .status
        .success()
        .then(|| serde_json::from_slice::<Value>(&out.stdout).ok())
        .flatten()
    else {
        return Sound::Unreadable;
    };
    if value["streams"][0]["codec_type"] != "audio" {
        return Sound::Unreadable;
    }
    let seconds = [&value["streams"][0], &value["format"]]
        .into_iter()
        .find_map(|s| {
            s["duration"]
                .as_str()?
                .parse::<f64>()
                .ok()
                .filter(|n| n.is_finite() && *n >= 0.)
        });
    Sound::Scheduled(seconds)
}

pub(super) fn sounds(stage: &Stage, base: &Path) -> Vec<Sound> {
    let mut files = HashMap::new();
    stage
        .audio
        .iter()
        .map(|clip| {
            let source = *files
                .entry(&clip.src)
                .or_insert_with(|| duration(&base.join(&clip.src)));
            let Sound::Scheduled(seconds) = source else {
                return source;
            };
            let available = if clip.looping {
                None
            } else {
                seconds.map(|s| (s - clip.start_sec).max(0.))
            };
            let length = match (available, clip.duration_sec) {
                (Some(length), Some(requested)) => Some(length.min(requested)),
                (s, None) | (None, s) => s,
            };
            Sound::Scheduled(length.map(|s| clip.at + s))
        })
        .collect()
}

#[derive(Debug, Serialize)]
pub(super) struct Issue {
    pub(super) code: &'static str,
    pub(super) frame: u32,
    pub(super) message: String,
    pub(super) path: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) subject: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) last_visible_frame: Option<u32>,
}

fn event(stage: &Stage, time: f64) -> u32 {
    (time * f64::from(stage.fps)).round() as u32
}

struct Interaction<'a> {
    scene: &'a Scene,
    cursor: &'a Cursor,
    click: &'a Click,
    path: String,
    frame: u32,
}

impl Interaction<'_> {
    fn last_visible(&self, track: &Track) -> Option<u32> {
        let frame = self.frame;
        let stage = &self.scene.stage;
        if track.at_frame(frame, stage.fps) > 0. {
            return None;
        }
        // Bounded search, even if an author supplies an hours-long timeline.
        (frame.saturating_sub(stage.fps.saturating_mul(10).min(60_000))..frame)
            .rev()
            .find(|&n| track.at_frame(n, stage.fps) > 0.)
    }

    fn issue(&self, code: &'static str, message: &str) -> Issue {
        Issue {
            code,
            frame: self.frame,
            path: self.path.clone(),
            message: message.to_owned(),
            subject: self.click.target.clone(),
            last_visible_frame: None,
        }
    }

    fn check(&self, issues: &mut Vec<Issue>) {
        let s = &self.scene.stage;
        if self.click.at < 0. || self.frame >= s.total_frames() {
            issues.push(self.issue("click_outside_stage", "Click has no frame in the film"));
            return;
        }
        let eval = |t: &Track| t.at_frame(self.frame, s.fps);
        if eval(&self.cursor.opacity) <= 0.
            || eval(&self.cursor.scale) <= 0.
            || self.cursor.size <= 0.
        {
            let mut issue = self.issue(
                "click_cursor_invisible",
                "The cursor is hidden at the click. Move its exit after the interaction.",
            );
            issue.last_visible_frame = self.last_visible(&self.cursor.opacity);
            issues.push(issue);
        }
        let xy = [
            eval(&self.cursor.x) / s.width as f32,
            eval(&self.cursor.y) / s.height as f32,
        ];
        if !xy.iter().all(|v| (0.0..1.0).contains(v)) {
            issues.push(self.issue("click_offscreen", "The hotspot falls outside the frame"));
            return;
        }
        let Some(target) = self.click.target.as_ref() else {
            return;
        };
        let mut matches = s
            .surfaces
            .iter()
            .enumerate()
            .filter(|(_, surface)| surface.name == *target);
        let Some((index, surface)) = matches.next() else {
            issues.push(self.issue("click_target_missing", "No surface has this name"));
            return;
        };
        if matches.next().is_some() {
            issues.push(self.issue(
                "click_target_ambiguous",
                "More than one surface has this name",
            ));
            return;
        }
        let frame = self.scene.frame(self.frame);
        let quad = &frame.quads[index];
        let ray = frame.view.ray(xy);
        if quad.opacity <= 0. || frame.view.project(quad).visible_bounds.is_none() {
            let mut issue = self.issue(
                "click_target_invisible",
                "The target is hidden or outside the frame",
            );
            if self.scene.motion.is_none() {
                issue.last_visible_frame = self.last_visible(&surface.opacity);
            }
            issues.push(issue);
        } else if ray.hit(quad).is_none() {
            issues.push(self.issue(
                "click_target_missed",
                "The hotspot misses the projected target",
            ));
        } else if let Some(other) = occluder(&frame, (ray, index)) {
            issues.push(self.issue(
                "click_target_occluded",
                &format!(
                    "The target is behind '{}' at the hotspot",
                    s.surfaces[other].name
                ),
            ));
        } else if s.overlay.iter().any(|overlay| {
            let Overlay::Rect {
                rect: [left, top, width, height],
                opacity,
                ..
            } = overlay
            else {
                return false;
            };
            eval(opacity) >= 1.
                && (*left..left + width).contains(&eval(&self.cursor.x))
                && (*top..top + height).contains(&eval(&self.cursor.y))
        }) {
            issues.push(self.issue(
                "click_target_occluded",
                "An opaque screen rectangle covers the target",
            ));
        }
    }
}

/// The depth test uses less-or-equal with surfaces submitted in document order.
pub(super) fn occluder(frame: &Frame, (ray, index): (Ray, usize)) -> Option<usize> {
    let target = ray.hit(&frame.quads[index])?;
    frame
        .quads
        .iter()
        .filter(|q| q.surface != index && q.opacity >= 1. && q.feather <= 0.)
        .filter_map(|q| ray.hit(q).map(|d| (d, q.surface)))
        .filter(|&(d, i)| d < target || (d <= target && i > index))
        .min_by(|(a, i), (b, j)| a.total_cmp(b).then(j.cmp(i)))
        .map(|(_, i)| i)
}

pub(super) fn diagnose(scene: &Scene, only: Option<u32>) -> Vec<Issue> {
    let s = &scene.stage;
    let mut issues = Vec::new();
    let include = |n| only.is_none_or(|f| f == n);
    for (i, item) in s.overlay.iter().enumerate() {
        match item {
            Overlay::Cursor(cursor) => {
                for (j, click) in cursor.clicks.iter().enumerate() {
                    let frame = (click.at * s.fps as f32).round() as u32;
                    if include(frame) {
                        Interaction {
                            scene,
                            cursor,
                            click,
                            path: format!("/overlay/{i}/clicks/{j}"),
                            frame,
                        }
                        .check(&mut issues);
                    }
                }
            }
            Overlay::Text(text) => {
                let settle = text.rise.at
                    + text.rise.duration
                    + text.stagger
                        * (text.text.split_whitespace().count().saturating_sub(1)) as f32;
                let frame = only.unwrap_or_else(|| {
                    ((settle * s.fps as f32).ceil() as u32).min(s.total_frames() - 1)
                });
                if text.opacity.at_frame(frame, s.fps) <= 0.
                    || (frame as f32 / s.fps as f32) < settle
                {
                    continue;
                }
                let ink = scene.assets.text_ink(i);
                let code = match ink {
                    None => "text_empty",
                    Some([x, y, right, bottom])
                        if x <= 0.
                            || y < 0.
                            || right >= s.width as f32
                            || bottom > s.height as f32 =>
                    {
                        "text_clipped"
                    }
                    Some(_) => continue,
                };
                issues.push(Issue {
                    code,
                    frame,
                    path: format!("/overlay/{i}"),
                    subject: Some(text.text.chars().take(80).collect()),
                    last_visible_frame: None,
                    message:"Settled text has no ink or touches the image boundary. Check font availability and framing.".into(),
                });
            }
            Overlay::Rect { .. }
            | Overlay::Image { .. }
            | Overlay::Layer { .. }
            | Overlay::Ripple { .. }
            | Overlay::Spotlight(_) => {}
        }
    }
    for (i, (clip, sound)) in s.audio.iter().zip(&scene.audio).enumerate() {
        let frame = event(s, clip.at);
        if !include(frame) {
            continue;
        }
        let (code, message) = match sound {
            Sound::Missing => ("audio_missing", "Audio file is missing"),
            Sound::ProbeFailed => (
                "audio_probe_failed",
                "Could not run ffprobe to inspect audio",
            ),
            Sound::Unreadable => ("audio_unreadable", "No playable audio stream"),
            Sound::Scheduled(Some(end)) if *end <= clip.at => {
                ("audio_empty", "No audio remains after the source trim")
            }
            Sound::Scheduled(_) if clip.at >= f64::from(s.total_frames()) / f64::from(s.fps) => (
                "audio_outside_stage",
                "Audio starts at or after the end of the film",
            ),
            Sound::Scheduled(_) => continue,
        };
        issues.push(Issue {
            code,
            frame,
            message: message.into(),
            subject: Some(clip.src.display().to_string()),
            path: format!("/audio/{i}"),
            last_visible_frame: None,
        });
    }
    issues.sort_by_key(|i| i.frame);
    issues
}
