use serde::Deserialize;

/// A scalar value animated over time.
///
/// Accepts a constant (`2.5`), eased keyframes (`[[0, 116], [5.4, 122]]`), pre-sampled per-frame
/// values (`[1.0, 1.2, 1.5]`), or pre-sampled values with an explicit sample rate
/// (`{ "frames": [1.0, 1.2], "fps": 60 }`).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Track {
    Const(f32),
    Keys(Vec<(f32, f32)>),
    /// Exact per-frame samples at the stage's frame rate (index = frame number).
    Frames(Vec<f32>),
    /// Pre-sampled values with an optional explicit sample rate (`fps` defaults to stage fps).
    Sampled {
        frames: Vec<f32>,
        #[serde(default)]
        fps: Option<f32>,
    },
}

impl Default for Track {
    fn default() -> Self {
        Self::Const(0.0)
    }
}

impl From<f32> for Track {
    fn from(v: f32) -> Self {
        Self::Const(v)
    }
}

impl Track {
    /// Evaluates the track at continuous time `t` (seconds).
    ///
    /// For [`Track::Frames`] without an explicit `fps`, `t` is treated as a 1 Hz sample index;
    /// prefer [`Track::at_frame`] when evaluating stage frames so `stage.fps` is applied exactly.
    #[must_use]
    pub fn at(&self, t: f32) -> f32 {
        self.at_time(t, 1.0)
    }

    /// Evaluates the track for discrete frame `index` at `stage_fps`.
    ///
    /// [`Track::Frames`] (and [`Track::Sampled`] matching `stage_fps`) returns the exact sample
    /// at `index` with no interpolation drift, clamping to the last sample past the end.
    #[must_use]
    pub fn at_frame(&self, index: u32, stage_fps: u32) -> f32 {
        let fps = stage_fps.max(1) as f32;
        match self {
            Self::Const(v) => *v,
            Self::Keys(_) => self.at_time(index as f32 / fps, fps),
            Self::Frames(frames) => sample_index(frames, index as usize),
            Self::Sampled {
                frames,
                fps: sample_fps,
            } => match sample_fps {
                None => sample_index(frames, index as usize),
                Some(rate) if (*rate - fps).abs() < 1e-3 => sample_index(frames, index as usize),
                Some(rate) => sample_linear(frames, (index as f32 / fps) * *rate),
            },
        }
    }

    fn at_time(&self, t: f32, default_fps: f32) -> f32 {
        match self {
            Self::Const(v) => *v,
            Self::Keys(keys) => eval_keys(keys, t),
            Self::Frames(frames) => sample_linear(frames, t * default_fps),
            Self::Sampled { frames, fps } => sample_linear(frames, t * fps.unwrap_or(default_fps)),
        }
    }

    /// Key times must rise strictly; returns the first offending index.
    pub(crate) fn unordered_key(&self) -> Option<usize> {
        match self {
            Self::Const(_) | Self::Frames(_) | Self::Sampled { .. } => None,
            Self::Keys(keys) => keys
                .windows(2)
                .position(|w| w[1].0 <= w[0].0)
                .map(|i| i + 1),
        }
    }

    pub(crate) const fn is_empty(&self) -> bool {
        match self {
            Self::Const(_) => false,
            Self::Keys(keys) => keys.is_empty(),
            Self::Frames(frames) | Self::Sampled { frames, .. } => frames.is_empty(),
        }
    }

    /// Returns `true` when an explicit sample rate on [`Track::Sampled`] is non-positive or `NaN`.
    pub(crate) fn has_invalid_fps(&self) -> bool {
        matches!(
            self,
            Self::Sampled {
                fps: Some(f),
                ..
            } if !f.is_finite() || *f <= 0.0
        )
    }
}

fn eval_keys(keys: &[(f32, f32)], t: f32) -> f32 {
    let (Some(&(t_first, v_first)), Some(&(t_last, v_last))) = (keys.first(), keys.last()) else {
        return 0.0;
    };
    if t <= t_first {
        return v_first;
    }
    if t >= t_last {
        return v_last;
    }
    let i = keys.partition_point(|&(tk, _)| tk <= t);
    let (t0, v0) = keys[i - 1];
    let (t1, v1) = keys[i];
    v0 + (v1 - v0) * ease_in_out_cubic((t - t0) / (t1 - t0))
}

fn sample_index(frames: &[f32], index: usize) -> f32 {
    let Some(&last) = frames.last() else {
        return 0.0;
    };
    frames.get(index).copied().unwrap_or(last)
}

fn sample_linear(frames: &[f32], pos: f32) -> f32 {
    let Some(&first) = frames.first() else {
        return 0.0;
    };
    if pos <= 0.0 || frames.len() == 1 {
        return first;
    }
    let max_idx = (frames.len() - 1) as f32;
    if pos >= max_idx {
        return frames[frames.len() - 1];
    }
    let lo = pos.floor() as usize;
    let hi = (lo + 1).min(frames.len() - 1);
    let frac = pos - lo as f32;
    frames[lo] + (frames[hi] - frames[lo]) * frac
}

#[must_use]
pub fn ease_in_out_cubic(x: f32) -> f32 {
    let x = x.clamp(0.0, 1.0);
    if x < 0.5 {
        4.0 * x * x * x
    } else {
        1.0 - (-2.0 * x + 2.0).powi(3) / 2.0
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holds_outside_keys_and_eases_between_them() {
        let track = Track::Keys(vec![(1.0, 10.0), (3.0, 20.0), (4.0, 0.0)]);
        assert_eq!(track.at(0.0), 10.0);
        assert_eq!(track.at(1.0), 10.0);
        assert_eq!(track.at(2.0), 15.0);
        assert!(track.at(1.5) < 12.5, "eases in rather than moving linearly");
        assert_eq!(track.at(3.0), 20.0);
        assert_eq!(track.at(9.0), 0.0);
    }

    #[test]
    fn parses_constants_keys_and_per_frame_samples_from_json() {
        let tracks: Vec<Track> = serde_json::from_str(
            r#"[2.5, [[0, 1], [2, 3]], [10, 12.5, 15], { "frames": [0, 10, 20], "fps": 60 }]"#,
        )
        .unwrap();
        assert_eq!(tracks[0], Track::Const(2.5));
        assert_eq!(tracks[1], Track::Keys(vec![(0.0, 1.0), (2.0, 3.0)]));
        assert_eq!(tracks[2], Track::Frames(vec![10.0, 12.5, 15.0]));
        assert_eq!(
            tracks[3],
            Track::Sampled {
                frames: vec![0.0, 10.0, 20.0],
                fps: Some(60.0),
            }
        );

        assert_eq!(tracks[2].at_frame(0, 30), 10.0);
        assert_eq!(tracks[2].at_frame(1, 30), 12.5);
        assert_eq!(tracks[2].at_frame(99, 30), 15.0);
        // 60 fps sampled at 30 fps advances 2 samples per stage frame
        assert_eq!(tracks[3].at_frame(0, 30), 0.0);
        assert_eq!(tracks[3].at_frame(1, 30), 20.0);
    }
}
