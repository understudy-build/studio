//! A sound placed on the stage timeline. All times are in seconds.

use serde::Deserialize;
use std::path::PathBuf;

use crate::StageError;

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Clip {
    pub src: PathBuf,
    #[serde(default)]
    pub at: f64,
    #[serde(default)]
    pub start_sec: f64,
    pub duration_sec: Option<f64>,
    #[serde(default = "unity")]
    pub volume: f64,
    #[serde(default, rename = "loop")]
    pub looping: bool,
    #[serde(default)]
    pub fade_in_sec: f64,
    #[serde(default)]
    pub fade_out_sec: f64,
}

const fn unity() -> f64 {
    1.0
}

impl Clip {
    pub(crate) fn validate(&self, index: usize) -> Result<(), StageError> {
        let invalid = |problem| StageError::InvalidAudio { index, problem };
        if self.src.as_os_str().is_empty() {
            return Err(invalid("missing source"));
        }
        if [
            self.at,
            self.start_sec,
            self.volume,
            self.fade_in_sec,
            self.fade_out_sec,
        ]
        .iter()
        .any(|v| !v.is_finite() || *v < 0.0)
        {
            return Err(invalid("time and volume must be finite and nonnegative"));
        }
        if let Some(duration) = self.duration_sec {
            if !duration.is_finite()
                || duration <= 0.0
                || self.fade_in_sec + self.fade_out_sec > duration
            {
                return Err(invalid("duration must be positive and cover both fades"));
            }
        } else if self.fade_out_sec > 0.0 {
            return Err(invalid("fade_out_sec requires duration_sec"));
        }
        Ok(())
    }
}
