//! Per-frame transform streams (`NDJSON` or JSON arrays) for code-mode choreography.
//!
//! External scripts (`TypeScript`, Python) can compute spring physics, beat-synced motion, or
//! procedural layouts and emit one JSON [`FrameOverride`] per line over `stdin` or in a file to
//! override camera and named surface transforms frame by frame.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{BufRead, BufReader};
use std::path::Path;

use serde::Deserialize;

use crate::{Stage, StageError};

/// Per-frame overrides applied on top of a [`Stage`]'s base tracks.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct FrameOverride {
    /// Optional explicit frame index; when omitted, sequential line order (`0, 1, 2, ...`) is used.
    #[serde(default)]
    pub frame: Option<u32>,
    #[serde(default)]
    pub camera: Option<CameraOverride>,
    /// Per-surface overrides keyed by surface `name`.
    #[serde(default)]
    pub surfaces: BTreeMap<String, SurfaceOverride>,
    /// Optional per-frame override of scalar shader parameters (`studio.params`).
    #[serde(default)]
    pub shader_params: Option<Vec<f32>>,
}

/// Optional camera transform overrides for a single frame.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct CameraOverride {
    #[serde(default)]
    pub target: Option<[f32; 3]>,
    #[serde(default)]
    pub distance: Option<f32>,
    #[serde(default)]
    pub elevation_deg: Option<f32>,
    #[serde(default)]
    pub azimuth_deg: Option<f32>,
    #[serde(default)]
    pub roll_deg: Option<f32>,
    #[serde(default)]
    pub focal_mm: Option<f32>,
    #[serde(default)]
    pub aperture: Option<f32>,
    #[serde(default)]
    pub pool_radius: Option<f32>,
}

/// Optional surface transform and styling overrides for a single frame.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct SurfaceOverride {
    #[serde(default)]
    pub position: Option<[f32; 3]>,
    #[serde(default)]
    pub rotation_deg: Option<[f32; 3]>,
    #[serde(default)]
    pub size: Option<[f32; 2]>,
    #[serde(default)]
    pub opacity: Option<f32>,
    #[serde(default)]
    pub feather: Option<f32>,
}

/// Indexed table of per-frame overrides, suitable for random-access review (`--at`) or preloaded
/// JSON files.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct MotionTrack {
    frames: BTreeMap<u32, FrameOverride>,
}

impl MotionTrack {
    /// Reads per-frame overrides from a file (either `NDJSON` lines or a JSON array).
    ///
    /// # Errors
    ///
    /// Returns [`StageError`] if the file cannot be read or any record fails to parse.
    pub fn load(path: &Path) -> Result<Self, StageError> {
        let file = File::open(path)?;
        Self::from_reader(BufReader::new(file))
    }

    /// Reads per-frame overrides from any buffered reader (`NDJSON` lines or a JSON array).
    ///
    /// # Errors
    ///
    /// Returns [`StageError`] if reading or JSON parsing fails.
    pub fn from_reader<R: BufRead>(mut reader: R) -> Result<Self, StageError> {
        let mut raw = String::new();
        reader.read_to_string(&mut raw)?;
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return Ok(Self::default());
        }
        let mut frames = BTreeMap::new();
        if trimmed.starts_with('[') {
            let list: Vec<FrameOverride> = serde_json::from_str(trimmed)?;
            for (seq, item) in list.into_iter().enumerate() {
                let idx = item.frame.unwrap_or(seq as u32);
                frames.insert(idx, item);
            }
        } else {
            let mut seq = 0_u32;
            for line in trimmed.lines() {
                let line = line.trim();
                if line.is_empty() {
                    continue;
                }
                let item: FrameOverride = serde_json::from_str(line)?;
                let idx = item.frame.unwrap_or(seq);
                frames.insert(idx, item);
                seq += 1;
            }
        }
        Ok(Self { frames })
    }

    /// Verifies every surface name referenced by the motion track exists in `stage`.
    ///
    /// # Errors
    ///
    /// Returns [`StageError::InvalidSurface`] if an override references an unknown surface name.
    pub fn validate_for_stage(&self, stage: &Stage) -> Result<(), StageError> {
        for item in self.frames.values() {
            validate_override_surfaces(item, stage)?;
        }
        Ok(())
    }

    #[must_use]
    pub fn for_frame(&self, index: u32) -> Option<&FrameOverride> {
        self.frames.get(&index)
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.frames.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.frames.is_empty()
    }
}

/// Validates that every surface key in `item` matches a declared surface in `stage`.
///
/// # Errors
///
/// Returns [`StageError::InvalidSurface`] for the first unknown surface name.
pub fn validate_override_surfaces(item: &FrameOverride, stage: &Stage) -> Result<(), StageError> {
    for name in item.surfaces.keys() {
        if !stage.surfaces.iter().any(|s| s.name == *name) {
            return Err(StageError::InvalidSurface {
                surface: name.clone(),
                problem: "referenced in motion override but not declared in stage.surfaces"
                    .to_owned(),
            });
        }
    }
    Ok(())
}

/// Lazy streaming reader for per-frame `NDJSON` (or pre-parsed JSON array) transform streams.
///
/// When fed `NDJSON` over `stdin`, lines are parsed incrementally as frames render so encoding can
/// start before the upstream producer finishes emitting all frames.
pub struct MotionStream<R: BufRead> {
    reader: Option<R>,
    buffered: BTreeMap<u32, FrameOverride>,
    next_seq: u32,
    line_buf: String,
    eof: bool,
}

impl<R: BufRead> std::fmt::Debug for MotionStream<R> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MotionStream")
            .field("buffered_frames", &self.buffered.len())
            .field("next_seq", &self.next_seq)
            .field("eof", &self.eof)
            .finish_non_exhaustive()
    }
}

impl<R: BufRead> MotionStream<R> {
    /// Creates a streaming reader over `reader`, detecting a leading `[` JSON array automatically.
    ///
    /// # Errors
    ///
    /// Returns [`StageError`] if reading or parsing a JSON array fails.
    pub fn new(mut reader: R) -> Result<Self, StageError> {
        let first_non_ws = loop {
            let buf = reader.fill_buf()?;
            if buf.is_empty() {
                break None;
            }
            if let Some(pos) = buf.iter().position(|b| !b.is_ascii_whitespace()) {
                let ch = buf[pos];
                reader.consume(pos);
                break Some(ch);
            }
            let len = buf.len();
            reader.consume(len);
        };
        if first_non_ws == Some(b'[') {
            let track = MotionTrack::from_reader(reader)?;
            return Ok(Self {
                reader: None,
                buffered: track.frames,
                next_seq: 0,
                line_buf: String::new(),
                eof: true,
            });
        }
        Ok(Self {
            reader: Some(reader),
            buffered: BTreeMap::new(),
            next_seq: 0,
            line_buf: String::new(),
            eof: first_non_ws.is_none(),
        })
    }

    /// Reads as many `NDJSON` records as needed to resolve frame `index` and returns its override,
    /// if any.
    ///
    /// # Errors
    ///
    /// Returns [`StageError`] if reading or JSON parsing fails.
    pub fn take_frame(&mut self, index: u32) -> Result<Option<FrameOverride>, StageError> {
        if let Some(found) = self.buffered.remove(&index) {
            return Ok(Some(found));
        }
        while !self.eof {
            let Some(reader) = self.reader.as_mut() else {
                self.eof = true;
                break;
            };
            self.line_buf.clear();
            let bytes = reader.read_line(&mut self.line_buf)?;
            if bytes == 0 {
                self.eof = true;
                break;
            }
            let trimmed = self.line_buf.trim();
            if trimmed.is_empty() {
                continue;
            }
            let item: FrameOverride = serde_json::from_str(trimmed)?;
            let item_idx = item.frame.unwrap_or(self.next_seq);
            self.next_seq += 1;
            if item_idx == index {
                return Ok(Some(item));
            }
            if item_idx > index {
                self.buffered.insert(item_idx, item);
                break;
            }
        }
        Ok(self.buffered.remove(&index))
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use super::*;

    #[test]
    fn parses_ndjson_and_json_array_motion_streams() {
        let ndjson = r#"
            {"camera": {"distance": 5.5, "azimuth_deg": 10.0}}
            {"frame": 2, "surfaces": {"card": {"position": [1, 2, 3], "rotation_deg": [0, 15, 0]}}}
        "#;
        let track = MotionTrack::from_reader(Cursor::new(ndjson)).unwrap();
        assert_eq!(track.len(), 2);
        assert_eq!(
            track
                .for_frame(0)
                .unwrap()
                .camera
                .as_ref()
                .unwrap()
                .distance,
            Some(5.5)
        );
        assert!(track.for_frame(1).is_none());
        assert_eq!(
            track.for_frame(2).unwrap().surfaces["card"].rotation_deg,
            Some([0.0, 15.0, 0.0])
        );

        let array = r#"[
            {"camera": {"distance": 4.0}},
            {"camera": {"distance": 6.0}}
        ]"#;
        let mut stream = MotionStream::new(Cursor::new(array)).unwrap();
        assert_eq!(
            stream
                .take_frame(0)
                .unwrap()
                .unwrap()
                .camera
                .unwrap()
                .distance,
            Some(4.0)
        );
        assert_eq!(
            stream
                .take_frame(1)
                .unwrap()
                .unwrap()
                .camera
                .unwrap()
                .distance,
            Some(6.0)
        );
        assert!(stream.take_frame(2).unwrap().is_none());
    }

    #[test]
    fn streams_ndjson_lazily_in_order_and_with_sparse_frame_ids() {
        let ndjson = concat!(
            r#"{"camera": {"distance": 3.0}}"#,
            "\n",
            r#"{"frame": 3, "camera": {"distance": 9.0}}"#,
            "\n"
        );
        let mut stream = MotionStream::new(Cursor::new(ndjson)).unwrap();
        assert_eq!(
            stream
                .take_frame(0)
                .unwrap()
                .unwrap()
                .camera
                .unwrap()
                .distance,
            Some(3.0)
        );
        assert!(stream.take_frame(1).unwrap().is_none());
        assert!(stream.take_frame(2).unwrap().is_none());
        assert_eq!(
            stream
                .take_frame(3)
                .unwrap()
                .unwrap()
                .camera
                .unwrap()
                .distance,
            Some(9.0)
        );
    }
}
