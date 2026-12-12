//! Choose shots by semantic importance, then spread ties across the timeline.

use super::Scene;
use serde::Serialize;
use std::collections::BTreeMap;
use understudy_build_stage::{Fill, Overlay, Track};

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Priority {
    Coverage = 10,
    Cue = 23,
    Neighbor = 30,
    Motion = 45,
    Transition = 60,
    Boundary = 300,
    Mark = 410,
    Action = 500,
    Problem = 700,
}

struct Candidate {
    priority: Priority,
    gap: u32,
    labels: Vec<&'static str>,
}

#[derive(Serialize)]
pub(super) struct Sample {
    pub(super) frame: u32,
    pub(super) labels: Vec<&'static str>,
    pub(super) problem: bool,
    pub(super) seconds: f64,
}

pub(super) struct Plan {
    candidates: BTreeMap<u32, Candidate>,
    last: u32,
    fps: u32,
}

impl Plan {
    fn mark(&mut self, frame: u32, (priority, label): (Priority, &'static str)) {
        if frame > self.last {
            return;
        }
        let entry = self.candidates.entry(frame).or_insert_with(|| Candidate {
            priority,
            gap: self.last,
            labels: Vec::new(),
        });
        if entry.labels.contains(&label) {
            return;
        }
        if priority > entry.priority {
            entry.priority = priority;
            entry.labels.insert(0, label);
        } else {
            entry.labels.push(label);
        }
    }

    fn at(&mut self, seconds: f32, reason: (Priority, &'static str)) {
        if seconds >= 0. {
            self.mark((seconds * self.fps as f32).round() as u32, reason);
        }
    }

    pub(super) fn cue(&mut self, frame: u32) {
        self.mark(frame, (Priority::Mark, "Mark"));
    }

    pub(super) fn problem(&mut self, frame: u32) {
        self.mark(frame.min(self.last), (Priority::Problem, "Review issue"));
    }

    fn nearby(&mut self, frame: u32, label: &'static str) {
        self.mark(frame, (Priority::Action, label));
        if frame > 0 {
            self.mark(frame - 1, (Priority::Neighbor, "Before"));
        }
        self.mark(frame.saturating_add(1), (Priority::Neighbor, "After"));
    }

    fn overlays(&mut self, scene: &Scene) {
        for o in &scene.stage.overlay {
            match o {
                Overlay::Cursor(cursor) => {
                    for c in &cursor.clicks {
                        self.nearby((c.at * self.fps as f32).round() as u32, "Click");
                        self.at(c.at + c.duration_sec * 0.5, (Priority::Cue, "Ripple"));
                    }
                }
                Overlay::Text(text) => {
                    let end = text.rise.at
                        + text.rise.duration
                        + text.stagger
                            * (text.text.split_whitespace().count().saturating_sub(1)) as f32;
                    self.at(text.rise.at, (Priority::Cue, "Title in"));
                    self.at(end, (Priority::Transition, "Title settled"));
                }
                Overlay::Layer { from, until, .. } => {
                    self.at(*from, (Priority::Transition, "Layer in"));
                    if let Some(t) = until {
                        self.at(*t, (Priority::Cue, "Layer out"));
                    }
                }
                Overlay::Image { rise: Some(r), .. } => {
                    self.at(r.at + r.duration, (Priority::Transition, "Image settled"));
                }
                Overlay::Ripple {
                    at, duration_sec, ..
                } => self.at(at + duration_sec * 0.5, (Priority::Cue, "Ripple")),
                Overlay::Spotlight(_)
                | Overlay::Image { rise: None, .. }
                | Overlay::Rect { .. } => {}
            }
        }
    }

    pub(super) fn build(scene: &Scene) -> Self {
        let s = &scene.stage;
        let mut plan = Self {
            candidates: BTreeMap::new(),
            last: s.total_frames() - 1,
            fps: s.fps,
        };
        plan.mark(0, (Priority::Boundary, "Opening"));
        plan.mark(plan.last, (Priority::Boundary, "Closing"));
        for &cut in &s.cuts {
            plan.nearby(cut, "Cut");
        }
        plan.overlays(scene);
        for clip in &s.audio {
            plan.at(clip.at as f32, (Priority::Cue, "Audio in"));
        }
        for surface in &s.surfaces {
            if let Fill::Textures { textures } = &surface.fill {
                for v in textures.iter().skip(1) {
                    plan.at(v.from, (Priority::Transition, "Texture"));
                    if let Some(w) = v.wipe {
                        plan.at(
                            v.from + w.duration_sec * 0.5,
                            (Priority::Transition, "Wipe midpoint"),
                        );
                        plan.at(v.from + w.duration_sec, (Priority::Cue, "Wipe end"));
                    }
                }
            }
        }
        plan.motion(scene);
        plan
    }

    fn motion(&mut self, scene: &Scene) {
        let s = &scene.stage;
        let camera = &s.camera;
        let camera_tracks = [
            &camera.distance,
            &camera.elevation_deg,
            &camera.azimuth_deg,
            &camera.roll_deg,
            &camera.focal_mm,
            &camera.aperture,
        ];
        for track in camera_tracks.into_iter().chain(camera.target.iter()) {
            if let Track::Keys(keys) = track {
                for &(t, _) in keys {
                    self.at(t, (Priority::Motion, "Camera key"));
                }
            }
        }
        let count = (self.last + 1).min(4096);
        let mut peak = (0., 0);
        let mut prior = None;
        let mut near = (f32::INFINITY, 0);
        let mut far = (0., 0);
        for i in 0..count {
            let frame = (u64::from(i) * u64::from(self.last)
                / u64::from(count.saturating_sub(1).max(1))) as u32;
            let ov = scene.motion.as_ref().and_then(|m| m.for_frame(frame));
            let view = s.view_at_frame(frame, ov.and_then(|m| m.camera.as_ref()));
            let width = view.focus * view.tan_half_vfov;
            if width < near.0 {
                near = (width, frame);
            }
            if width > far.0 {
                far = (width, frame);
            }
            let signature = [
                view.position,
                view.forward,
                view.right,
                [view.focus, view.tan_half_vfov, view.coc_scale],
            ];
            if let Some(old) = prior {
                let speed = signature
                    .iter()
                    .flatten()
                    .zip(old)
                    .map(|(a, b): (&f32, f32)| (a - b).abs())
                    .sum::<f32>();
                if speed > peak.0 {
                    peak = (speed, frame);
                }
            }
            prior = Some(signature.into_iter().flatten());
        }
        if near.0 < far.0 {
            self.mark(near.1, (Priority::Motion, "Closest"));
            self.mark(far.1, (Priority::Motion, "Widest"));
        }
        if peak.0 > 0. {
            self.mark(peak.1, (Priority::Motion, "Peak camera motion"));
        }
        for surface in &s.surfaces {
            for track in surface
                .position
                .iter()
                .chain(&surface.rotation_deg)
                .chain([&surface.opacity])
            {
                match track {
                    Track::Const(_) => {}
                    Track::Keys(keys) => {
                        for &(t, _) in keys {
                            self.at(t, (Priority::Motion, "Surface key"));
                        }
                    }
                    Track::Frames(_) | Track::Sampled { .. } => {
                        let mut previous = track.at_frame(0, self.fps);
                        let mut fastest = (0., 0);
                        for i in 1..count {
                            let frame =
                                (u64::from(i) * u64::from(self.last) / u64::from(count - 1)) as u32;
                            let value = track.at_frame(frame, self.fps);
                            let delta = (value - previous).abs();
                            if delta > fastest.0 {
                                fastest = (delta, frame);
                            }
                            previous = value;
                        }
                        if fastest.0 > 0. {
                            self.mark(fastest.1, (Priority::Motion, "Surface change"));
                        }
                    }
                }
            }
        }
    }

    pub(super) fn select(mut self, limit: u32) -> Vec<Sample> {
        let mut chosen: Vec<Sample> = Vec::new();
        // Keep enough even coverage to show motion between scheduled events.
        let steps = (limit * 2).min(self.last).max(1);
        for i in 0..=steps {
            self.mark(
                (u64::from(i) * u64::from(self.last) / u64::from(steps)) as u32,
                (Priority::Coverage, "Timeline"),
            );
        }
        while chosen.len() < limit as usize {
            let best = self.candidates.iter().max_by_key(|(index, candidate)| {
                // A vacant sixth of the film is worth a transition. A vacant third
                // still can't displace a click or issue. Keep ties deterministic.
                let spread =
                    (u64::from(candidate.gap) * 300 / u64::from(self.last.max(1))).min(100);
                (
                    candidate.priority as u64 + spread,
                    candidate.gap,
                    std::cmp::Reverse(**index),
                )
            });
            let Some((&frame, _)) = best else { break };
            let Some(candidate) = self.candidates.remove(&frame) else {
                break;
            };
            for (index, remaining) in &mut self.candidates {
                remaining.gap = remaining.gap.min(index.abs_diff(frame));
            }
            chosen.push(Sample {
                frame,
                labels: candidate.labels,
                problem: candidate.priority == Priority::Problem,
                seconds: f64::from(frame) / f64::from(self.fps),
            });
        }
        chosen.sort_by_key(|s| s.frame);
        chosen
    }
}
