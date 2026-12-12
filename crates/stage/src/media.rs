//! Video clip (`ffmpeg` stream) and image frame-sequence texture sources.
//!
//! Both `LensEngine` screens and `StageEngine` surfaces/overlays share [`DynamicMedia`] and
//! [`MediaStream`] so live browser recordings (MP4, MOV, `WebM` with alpha, `ProRes` 4444) and
//! numbered frame sequences (directories or printf patterns such as `frames/frame_%04d.png`)
//! decode identically for single-frame seeks and pipelined streaming renders.

use std::cmp::Ordering;
use std::fs;
use std::io::BufReader;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};

use image::RgbaImage;
use serde::Deserialize;
use thiserror::Error;

const VIDEO_EXTENSIONS: &[&str] = &["mp4", "mov", "webm", "mkv", "m4v", "avi", "gif"];
const SEQUENCE_IMAGE_EXTENSIONS: &[&str] = &["png", "jpg", "jpeg"];

#[derive(Debug, Error)]
pub enum MediaError {
    #[error("invalid media time {0}")]
    InvalidTime(f32),
    #[error("no image frames found for sequence '{0}'")]
    EmptySequence(PathBuf),
    #[error("invalid frame-sequence pattern '{0}'")]
    InvalidPattern(PathBuf),
    #[error("external tool '{tool}' failed: {message}")]
    ToolFailed { tool: &'static str, message: String },
    #[error("video stream has invalid dimensions {width}x{height}")]
    InvalidDimensions { width: u32, height: u32 },
    #[error("decoded frame size mismatch: expected {expected} bytes, got {actual}")]
    FrameSizeMismatch { expected: usize, actual: usize },
    #[error("io error at '{path}': {source}")]
    Io {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("image decode error at '{path}': {source}")]
    Image {
        path: PathBuf,
        #[source]
        source: image::ImageError,
    },
    #[error("ffprobe json parse error: {0}")]
    Json(#[from] serde_json::Error),
}

/// Classification of a texture path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Static,
    Video,
    Sequence,
}

/// Playback parameters for a video clip or image frame sequence.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct MediaOptions {
    /// Override frame rate (defaults to stage/timeline fps for sequences, probed fps for video).
    pub fps: Option<f32>,
    /// Loop from frame 0 after reaching the end instead of holding the last frame.
    pub looping: bool,
    /// Start offset into the clip or sequence, in seconds.
    pub start_sec: f32,
}

/// Probed video stream metadata returned by `ffprobe`.
#[derive(Debug, Clone, PartialEq)]
pub struct VideoInfo {
    pub width: u32,
    pub height: u32,
    pub fps: f32,
    pub duration_sec: Option<f32>,
    pub codec: String,
}

/// Classifies `path` as a static image, a video file, or an image frame sequence.
#[must_use]
pub fn classify_media_path(path: &Path) -> MediaKind {
    if path.is_dir() || is_printf_pattern(path) {
        return MediaKind::Sequence;
    }
    if let Some(ext) = path.extension().and_then(|e| e.to_str())
        && VIDEO_EXTENSIONS.iter().any(|v| ext.eq_ignore_ascii_case(v))
    {
        return MediaKind::Video;
    }
    MediaKind::Static
}

fn is_printf_pattern(path: &Path) -> bool {
    path.file_name()
        .and_then(|n| n.to_str())
        .is_some_and(|name| parse_printf_pattern(name).is_some())
}

/// Splits a filename like `frame_%04d.png` into `(prefix, suffix)`.
fn parse_printf_pattern(name: &str) -> Option<(&str, &str)> {
    let pct = name.find('%')?;
    let (prefix, rest) = name.split_at(pct);
    let after_pct = rest.strip_prefix('%')?;
    let d_pos = after_pct.find('d')?;
    let (spec, tail) = after_pct.split_at(d_pos);
    if !spec.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let suffix = tail.strip_prefix('d')?;
    Some((prefix, suffix))
}

#[derive(Deserialize)]
struct FfprobeOut {
    streams: Vec<FfprobeStream>,
    #[serde(default)]
    format: FfprobeFormat,
}

#[derive(Deserialize)]
struct FfprobeStream {
    width: u32,
    height: u32,
    r_frame_rate: Option<String>,
    duration: Option<String>,
    codec_name: Option<String>,
    start_time: Option<String>,
}

#[derive(Default, Deserialize)]
struct FfprobeFormat {
    duration: Option<String>,
    start_time: Option<String>,
}

/// Probes a video file's dimensions, frame rate, codec, and duration via `ffprobe`.
///
/// # Errors
///
/// Returns [`MediaError`] if `ffprobe` cannot be executed, returns non-zero, or yields invalid
/// stream metadata.
pub fn probe_video(path: &Path) -> Result<VideoInfo, MediaError> {
    Ok(probe(path)?.0)
}

fn probe(path: &Path) -> Result<(VideoInfo, bool), MediaError> {
    let out = Command::new("ffprobe")
        .args([
            "-v",
            "error",
            "-select_streams",
            "v:0",
            "-show_entries",
            "stream=width,height,r_frame_rate,duration,codec_name,start_time",
            "-show_entries",
            "format=duration,start_time",
            "-of",
            "json",
        ])
        .arg(path)
        .output()
        .map_err(|e| MediaError::ToolFailed {
            tool: "ffprobe",
            message: e.to_string(),
        })?;
    if !out.status.success() {
        return Err(MediaError::ToolFailed {
            tool: "ffprobe",
            message: String::from_utf8_lossy(&out.stderr).into_owned(),
        });
    }
    let parsed: FfprobeOut = serde_json::from_slice(&out.stdout)?;
    let stream = parsed
        .streams
        .first()
        .ok_or_else(|| MediaError::ToolFailed {
            tool: "ffprobe",
            message: format!("no video stream found in '{}'", path.display()),
        })?;
    if stream.width == 0 || stream.height == 0 {
        return Err(MediaError::InvalidDimensions {
            width: stream.width,
            height: stream.height,
        });
    }
    let fps = stream
        .r_frame_rate
        .as_deref()
        .and_then(parse_ratio)
        .unwrap_or(30.0);
    let duration_sec = stream
        .duration
        .as_deref()
        .or(parsed.format.duration.as_deref())
        .and_then(|s| s.parse::<f32>().ok())
        .filter(|d| d.is_finite() && *d > 0.0);
    let starts_at_zero = [&stream.start_time, &parsed.format.start_time]
        .iter()
        .all(|time| time.as_deref().and_then(|s| s.parse::<f64>().ok()) == Some(0.));
    Ok((
        VideoInfo {
            width: stream.width,
            height: stream.height,
            fps,
            duration_sec,
            codec: stream.codec_name.clone().unwrap_or_default(),
        },
        starts_at_zero,
    ))
}

fn parse_ratio(s: &str) -> Option<f32> {
    if let Some((num, den)) = s.split_once('/') {
        let n: f32 = num.trim().parse().ok()?;
        let d: f32 = den.trim().parse().ok()?;
        if d > 0.0 && n > 0.0 {
            return Some(n / d);
        }
        return None;
    }
    s.trim().parse::<f32>().ok().filter(|v| *v > 0.0)
}

/// Lists and naturally sorts every image frame in a directory or printf pattern (e.g.
/// `frames/frame_%04d.png`).
///
/// # Errors
///
/// Returns [`MediaError`] if the directory cannot be read, the pattern is invalid, or no matching
/// image files exist.
pub fn list_sequence_frames(path: &Path) -> Result<Vec<PathBuf>, MediaError> {
    if path.is_dir() {
        let mut files = Vec::new();
        for entry in fs::read_dir(path).map_err(|source| MediaError::Io {
            path: path.to_path_buf(),
            source,
        })? {
            let entry = entry.map_err(|source| MediaError::Io {
                path: path.to_path_buf(),
                source,
            })?;
            let p = entry.path();
            if p.is_file()
                && p.extension().and_then(|e| e.to_str()).is_some_and(|ext| {
                    SEQUENCE_IMAGE_EXTENSIONS
                        .iter()
                        .any(|k| ext.eq_ignore_ascii_case(k))
                })
            {
                files.push(p);
            }
        }
        files.sort_by(|a, b| natural_cmp(&a.to_string_lossy(), &b.to_string_lossy()));
        if files.is_empty() {
            return Err(MediaError::EmptySequence(path.to_path_buf()));
        }
        return Ok(files);
    }

    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| MediaError::InvalidPattern(path.to_path_buf()))?;
    let (prefix, suffix) = parse_printf_pattern(file_name)
        .ok_or_else(|| MediaError::InvalidPattern(path.to_path_buf()))?;
    let parent = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));

    let mut matched: Vec<(u64, PathBuf)> = Vec::new();
    for entry in fs::read_dir(parent).map_err(|source| MediaError::Io {
        path: parent.to_path_buf(),
        source,
    })? {
        let entry = entry.map_err(|source| MediaError::Io {
            path: parent.to_path_buf(),
            source,
        })?;
        let p = entry.path();
        if !p.is_file() {
            continue;
        }
        let Some(name) = p.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        if let Some(mid) = name
            .strip_prefix(prefix)
            .and_then(|s| s.strip_suffix(suffix))
            && !mid.is_empty()
            && mid.bytes().all(|b| b.is_ascii_digit())
            && let Ok(num) = mid.parse::<u64>()
        {
            matched.push((num, p));
        }
    }
    matched.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    if matched.is_empty() {
        return Err(MediaError::EmptySequence(path.to_path_buf()));
    }
    Ok(matched.into_iter().map(|(_, p)| p).collect())
}

fn natural_cmp(a: &str, b: &str) -> Ordering {
    let mut ai = a.as_bytes();
    let mut bi = b.as_bytes();
    while !ai.is_empty() && !bi.is_empty() {
        if ai[0].is_ascii_digit() && bi[0].is_ascii_digit() {
            let a_end = ai
                .iter()
                .position(|c| !c.is_ascii_digit())
                .unwrap_or(ai.len());
            let b_end = bi
                .iter()
                .position(|c| !c.is_ascii_digit())
                .unwrap_or(bi.len());
            let (a_num, a_rest) = ai.split_at(a_end);
            let (b_num, b_rest) = bi.split_at(b_end);
            let a_trim = trim_leading_zeros(a_num);
            let b_trim = trim_leading_zeros(b_num);
            let ord = a_trim
                .len()
                .cmp(&b_trim.len())
                .then_with(|| a_trim.cmp(b_trim))
                .then_with(|| a_num.len().cmp(&b_num.len()));
            if ord != Ordering::Equal {
                return ord;
            }
            ai = a_rest;
            bi = b_rest;
        } else {
            let ord = ai[0].cmp(&bi[0]);
            if ord != Ordering::Equal {
                return ord;
            }
            ai = &ai[1..];
            bi = &bi[1..];
        }
    }
    ai.len().cmp(&bi.len())
}

fn trim_leading_zeros(bytes: &[u8]) -> &[u8] {
    let idx = bytes.iter().position(|&b| b != b'0').unwrap_or(bytes.len());
    &bytes[idx..]
}

#[derive(Debug, Clone)]
struct Video {
    starts_at_zero: bool,
    path: PathBuf,
    codec: String,
    timeline_fps: f32,
    duration_sec: Option<f32>,
    looping: bool,
}

#[derive(Debug, Clone)]
enum DynamicSourceKind {
    Video(Video),
    Sequence(Sequence),
}

/// A probed video clip or image frame sequence that supports both random-access frame seeks and
/// sequential `ffmpeg`/image streaming.
#[derive(Debug, Clone)]
pub struct DynamicMedia {
    width: u32,
    height: u32,
    fps: f32,
    start_sec: f32,
    kind: DynamicSourceKind,
}

pub(crate) enum Selection {
    All,
    Range(std::ops::Range<u64>),
    Samples(Vec<u64>),
}

impl Selection {
    fn open(self, mut cmd: Command, fps: f32) -> Result<StreamInner, MediaError> {
        let mut filter = format!("fps={fps:.6}");
        // Preserve the last frame for holds. Select after resampling and before the
        // RGBA conversion. Passthrough keeps ffmpeg from filling the gaps back in.
        let (next_frame, samples) = match self {
            Self::All => (0, None),
            Self::Range(range) => {
                let (start, end) = (range.start, range.end);
                filter = format!(
                    "{filter},tpad=stop_mode=clone:stop=-1,trim=start_frame={start}:end_frame={end}"
                );
                cmd.args(["-fps_mode", "passthrough"]);
                (start, None)
            }
            Self::Samples(frames) => {
                let selection = frames
                    .iter()
                    .map(|n| format!("eq(n,{n})"))
                    .collect::<Vec<_>>()
                    .join("+");
                let end = frames.last().copied().unwrap_or_default().saturating_add(1);
                filter = format!(
                    "{filter},tpad=stop_mode=clone:stop=-1,trim=end_frame={end},select='{selection}'"
                );
                cmd.args(["-fps_mode", "passthrough"]);
                (0, Some(frames))
            }
        };
        cmd.args(["-vf", &filter]);
        Ok(StreamInner::Video {
            reader: spawn_video_reader(cmd)?,
            eof: false,
            next_frame,
            samples,
        })
    }
}

impl DynamicMedia {
    /// Probes a video file or image frame sequence at `path`.
    ///
    /// # Errors
    ///
    /// Returns [`MediaError`] if the video cannot be probed, the sequence is empty, or the first
    /// image cannot be decoded.
    pub fn open(path: &Path, options: MediaOptions, default_fps: f32) -> Result<Self, MediaError> {
        let start_sec = options.start_sec.max(0.0);
        match classify_media_path(path) {
            MediaKind::Video => {
                let (info, starts_at_zero) = probe(path)?;
                let fps = options.fps.unwrap_or(info.fps).max(1e-3);
                Ok(Self {
                    width: info.width,
                    height: info.height,
                    fps,
                    start_sec,
                    kind: DynamicSourceKind::Video(Video {
                        starts_at_zero,
                        path: path.to_path_buf(),
                        codec: info.codec,
                        duration_sec: info.duration_sec,
                        timeline_fps: default_fps.max(1e-3),
                        looping: options.looping,
                    }),
                })
            }
            MediaKind::Sequence => {
                let frames = list_sequence_frames(path)?;
                let first = &frames[0];
                let (width, height) =
                    image::image_dimensions(first).map_err(|source| MediaError::Image {
                        path: first.clone(),
                        source,
                    })?;
                if width == 0 || height == 0 {
                    return Err(MediaError::InvalidDimensions { width, height });
                }
                let fps = options.fps.unwrap_or(default_fps).max(1e-3);
                Ok(Self {
                    width,
                    height,
                    fps,
                    start_sec,
                    kind: DynamicSourceKind::Sequence(Sequence {
                        frames,
                        looping: options.looping,
                    }),
                })
            }
            MediaKind::Static => Err(MediaError::InvalidPattern(path.to_path_buf())),
        }
    }

    #[must_use]
    pub const fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    #[must_use]
    pub const fn fps(&self) -> f32 {
        self.fps
    }

    #[must_use]
    pub const fn frame_count(&self) -> Option<usize> {
        match &self.kind {
            DynamicSourceKind::Sequence(seq) => Some(seq.frames.len()),
            DynamicSourceKind::Video(_) => None,
        }
    }

    /// Full source duration before applying the playback offset or looping.
    #[must_use]
    pub fn duration_sec(&self) -> Option<f32> {
        match &self.kind {
            DynamicSourceKind::Video(video) => video.duration_sec,
            DynamicSourceKind::Sequence(sequence) => Some(sequence.frames.len() as f32 / self.fps),
        }
    }

    /// Decodes one RGBA8 frame at `local_time_sec`. Video uses the timeline rate passed to
    /// [`Self::open`] so an export at that rate selects the same frame.
    ///
    /// # Errors
    ///
    /// Returns [`MediaError`] if seeking or image decoding fails.
    pub fn frame_at(&self, local_time_sec: f32) -> Result<RgbaImage, MediaError> {
        if !local_time_sec.is_finite() {
            return Err(MediaError::InvalidTime(local_time_sec));
        }
        let t = local_time_sec.max(0.0) + self.start_sec;
        match &self.kind {
            DynamicSourceKind::Sequence(seq) => {
                let idx = seq.index(t * self.fps);
                decode_sequence_frame(&seq.frames[idx], self.width, self.height)
            }
            DynamicSourceKind::Video(video) => {
                let frame = (local_time_sec.max(0.0) * video.timeline_fps).round() as u64;
                let mut cmd = video.input(self.start_sec);
                // Select after resampling. Seeking to a timestamp first can skip a repeated
                // frame, or return no pixels past the last presentation timestamp.
                let filter = format!(
                    "fps={:.6},tpad=stop_mode=clone:stop=-1,trim=start_frame={frame}",
                    video.timeline_fps
                );
                cmd.args(["-vf", &filter, "-frames:v", "1"]);
                decode_video_frame(cmd, self.dimensions())
            }
        }
    }

    /// Opens a sequential frame stream resampled to `target_fps` for pipelined video rendering.
    ///
    /// # Errors
    ///
    /// Returns [`MediaError`] if spawning `ffmpeg` fails.
    pub fn open_stream(&self, target_fps: f32) -> Result<MediaStream, MediaError> {
        self.stream(target_fps, Selection::All)
    }

    pub(crate) fn stream(
        &self,
        target_fps: f32,
        selection: Selection,
    ) -> Result<MediaStream, MediaError> {
        let frame_bytes = (self.width as usize) * (self.height as usize) * 4;
        match &self.kind {
            DynamicSourceKind::Sequence(seq) => Ok(MediaStream {
                width: self.width,
                height: self.height,
                fps: self.fps,
                start_sec: self.start_sec,
                buf: vec![0_u8; frame_bytes],
                has_frame: false,
                inner: StreamInner::Sequence {
                    seq: seq.clone(),
                    last_index: None,
                },
            }),
            DynamicSourceKind::Video(video) => {
                // On an offset or trimmed video, rawvideo's implicit frame sync can pad
                // the leading timestamp. Keep the sequential decoder for those clips.
                let selection = if video.starts_at_zero && self.start_sec == 0. {
                    selection
                } else {
                    Selection::All
                };
                let fps = target_fps.max(1e-3);
                Ok(MediaStream {
                    width: self.width,
                    height: self.height,
                    fps,
                    start_sec: self.start_sec,
                    buf: vec![0_u8; frame_bytes],
                    has_frame: false,
                    inner: selection.open(video.input(self.start_sec), fps)?,
                })
            }
        }
    }
}

#[derive(Debug, Clone)]
struct Sequence {
    frames: Vec<PathBuf>,
    looping: bool,
}

impl Sequence {
    fn index(&self, position: f32) -> usize {
        // Dividing a frame by its rate and multiplying back may land one ULP below the integer.
        let len = self.frames.len();
        let raw = position.next_up().floor() as usize;
        if self.looping {
            raw % len
        } else {
            raw.min(len - 1)
        }
    }
}

struct VideoReader {
    child: Child,
    stdout: BufReader<ChildStdout>,
}

impl std::fmt::Debug for VideoReader {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoReader")
            .field("pid", &self.child.id())
            .finish_non_exhaustive()
    }
}

impl Drop for VideoReader {
    fn drop(&mut self) {
        drop(self.child.kill());
        drop(self.child.wait());
    }
}

#[derive(Debug)]
enum StreamInner {
    Video {
        reader: VideoReader,
        eof: bool,
        next_frame: u64,
        samples: Option<Vec<u64>>,
    },
    Sequence {
        seq: Sequence,
        last_index: Option<usize>,
    },
}

/// Sequential RGBA8 frame stream backed by either an `ffmpeg` pipe or a frame-sequence directory.
#[derive(Debug)]
pub struct MediaStream {
    width: u32,
    height: u32,
    fps: f32,
    start_sec: f32,
    buf: Vec<u8>,
    has_frame: bool,
    inner: StreamInner,
}

impl MediaStream {
    #[must_use]
    pub const fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    /// Advances the stream to `local_time_sec` (seconds since the clip started).
    ///
    /// Returns `Ok(Some(rgba_bytes))` when a new frame was decoded, or `Ok(None)` when the
    /// previously uploaded GPU texture should be kept unchanged (for example, before clip start,
    /// when a lower-fps sequence repeats a frame, or after EOF on a non-looping clip).
    ///
    /// # Errors
    ///
    /// Returns [`MediaError`] if reading from `ffmpeg` or decoding a sequence frame fails.
    pub fn frame_for_time(&mut self, local_time_sec: f32) -> Result<Option<&[u8]>, MediaError> {
        if local_time_sec < 0.0 {
            return Ok(None);
        }
        match &mut self.inner {
            StreamInner::Sequence { seq, last_index } => {
                let t = (local_time_sec + self.start_sec).max(0.0);
                let idx = seq.index(t * self.fps);
                if *last_index == Some(idx) && self.has_frame {
                    return Ok(None);
                }
                let img = decode_sequence_frame(&seq.frames[idx], self.width, self.height)?;
                self.buf.copy_from_slice(img.as_raw());
                *last_index = Some(idx);
                self.has_frame = true;
                Ok(Some(&self.buf))
            }
            StreamInner::Video {
                reader,
                eof,
                next_frame,
                samples,
            } => {
                if *eof {
                    return Ok(None);
                }
                let target_index = (local_time_sec * self.fps).round().max(0.0) as u64;
                let target_index = if let Some(frames) = samples {
                    frames
                        .binary_search(&target_index)
                        .map_err(|_insertion| MediaError::InvalidTime(local_time_sec))?
                        as u64
                } else {
                    target_index
                };
                let mut updated = false;
                while *next_frame <= target_index {
                    if read_exact_or_eof(&mut reader.stdout, &mut self.buf)? {
                        *next_frame += 1;
                        self.has_frame = true;
                        updated = true;
                    } else {
                        *eof = true;
                        break;
                    }
                }
                Ok(updated.then_some(self.buf.as_slice()))
            }
        }
    }
}

fn read_exact_or_eof<R: std::io::Read>(reader: &mut R, buf: &mut [u8]) -> Result<bool, MediaError> {
    let mut read_total = 0_usize;
    while read_total < buf.len() {
        let n = reader
            .read(&mut buf[read_total..])
            .map_err(|e| MediaError::ToolFailed {
                tool: "ffmpeg",
                message: e.to_string(),
            })?;
        if n == 0 {
            return Ok(false);
        }
        read_total += n;
    }
    Ok(true)
}

const fn alpha_decoder_for_codec(codec: &str) -> Option<&'static str> {
    // Native FFmpeg VP8/VP9 decoders discard alpha planes; libvpx preserves yuva420p.
    if codec.eq_ignore_ascii_case("vp9") {
        Some("libvpx-vp9")
    } else if codec.eq_ignore_ascii_case("vp8") {
        Some("libvpx")
    } else {
        None
    }
}

impl Video {
    fn input(&self, start_sec: f32) -> Command {
        let mut cmd = Command::new("ffmpeg");
        cmd.args(["-v", "error", "-nostdin"]);
        if let Some(dec) = alpha_decoder_for_codec(&self.codec) {
            cmd.args(["-c:v", dec]);
        }
        if self.looping {
            cmd.args(["-stream_loop", "-1"]);
        }
        if start_sec > 0.0 {
            cmd.args(["-ss", &format!("{start_sec:.6}")]);
        }
        cmd.arg("-i").arg(&self.path).args(["-an", "-sn", "-dn"]);
        cmd
    }
}

fn spawn_video_reader(mut cmd: Command) -> Result<VideoReader, MediaError> {
    cmd.args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    let mut child = cmd.spawn().map_err(|e| MediaError::ToolFailed {
        tool: "ffmpeg",
        message: e.to_string(),
    })?;
    let stdout = child.stdout.take().ok_or_else(|| MediaError::ToolFailed {
        tool: "ffmpeg",
        message: "stdout pipe unavailable".to_owned(),
    })?;
    Ok(VideoReader {
        child,
        stdout: BufReader::with_capacity(4 * 1024 * 1024, stdout),
    })
}

fn decode_video_frame(
    mut cmd: Command,
    (width, height): (u32, u32),
) -> Result<RgbaImage, MediaError> {
    let expected = (width as usize) * (height as usize) * 4;
    let out = cmd
        .args(["-f", "rawvideo", "-pix_fmt", "rgba", "-"])
        .output()
        .map_err(|e| MediaError::ToolFailed {
            tool: "ffmpeg",
            message: e.to_string(),
        })?;
    if !out.status.success() {
        return Err(MediaError::ToolFailed {
            tool: "ffmpeg",
            message: String::from_utf8_lossy(&out.stderr).into_owned(),
        });
    }
    let raw = out.stdout;
    if raw.len() != expected {
        return Err(MediaError::FrameSizeMismatch {
            expected,
            actual: raw.len(),
        });
    }
    RgbaImage::from_raw(width, height, raw).ok_or(MediaError::FrameSizeMismatch {
        expected,
        actual: 0,
    })
}

fn decode_sequence_frame(
    path: &Path,
    expected_w: u32,
    expected_h: u32,
) -> Result<RgbaImage, MediaError> {
    let img = image::open(path)
        .map_err(|source| MediaError::Image {
            path: path.to_path_buf(),
            source,
        })?
        .into_rgba8();
    if img.dimensions() == (expected_w, expected_h) {
        Ok(img)
    } else {
        Ok(image::imageops::resize(
            &img,
            expected_w,
            expected_h,
            image::imageops::FilterType::Triangle,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_static_video_and_sequence_paths() {
        assert_eq!(
            classify_media_path(Path::new("page.png")),
            MediaKind::Static
        );
        assert_eq!(
            classify_media_path(Path::new("hero.svg")),
            MediaKind::Static
        );
        assert_eq!(classify_media_path(Path::new("demo.mp4")), MediaKind::Video);
        assert_eq!(
            classify_media_path(Path::new("overlay.webm")),
            MediaKind::Video
        );
        assert_eq!(
            classify_media_path(Path::new("frames/frame_%04d.png")),
            MediaKind::Sequence
        );
        assert_eq!(
            classify_media_path(Path::new("frames/%d.jpg")),
            MediaKind::Sequence
        );
    }

    #[test]
    fn naturally_sorts_frame_names() {
        let mut names = vec!["frame_10.png", "frame_2.png", "frame_1.png", "frame_02.png"];
        names.sort_by(|a, b| natural_cmp(a, b));
        assert_eq!(
            names,
            vec!["frame_1.png", "frame_2.png", "frame_02.png", "frame_10.png"]
        );
    }

    #[test]
    fn loads_and_streams_image_sequence_from_directory_and_pattern() {
        let dir = std::env::temp_dir().join(format!("studio-media-seq-{}", std::process::id()));
        drop(fs::remove_dir_all(&dir));
        fs::create_dir_all(&dir).unwrap();

        let colors = [
            image::Rgba([255, 0, 0, 255]),
            image::Rgba([0, 255, 0, 255]),
            image::Rgba([0, 0, 255, 255]),
        ];
        for (i, c) in colors.iter().enumerate() {
            let img = RgbaImage::from_pixel(16, 16, *c);
            img.save(dir.join(format!("frame_{i:04}.png"))).unwrap();
        }

        // Directory mode
        let media = DynamicMedia::open(
            &dir,
            MediaOptions {
                fps: Some(10.0),
                looping: false,
                start_sec: 0.0,
            },
            30.0,
        )
        .unwrap();
        assert_eq!(media.dimensions(), (16, 16));
        assert_eq!(media.frame_count(), Some(3));
        assert_eq!(*media.frame_at(0.0).unwrap().get_pixel(0, 0), colors[0]);
        assert_eq!(*media.frame_at(0.15).unwrap().get_pixel(0, 0), colors[1]);
        assert_eq!(*media.frame_at(9.0).unwrap().get_pixel(0, 0), colors[2]);

        // Printf pattern + looping mode
        let pattern = dir.join("frame_%04d.png");
        let looping = DynamicMedia::open(
            &pattern,
            MediaOptions {
                fps: Some(10.0),
                looping: true,
                start_sec: 0.0,
            },
            30.0,
        )
        .unwrap();
        assert_eq!(*looping.frame_at(0.35).unwrap().get_pixel(0, 0), colors[0]);

        let mut stream = looping.open_stream(10.0).unwrap();
        let f0 = stream.frame_for_time(0.0).unwrap().unwrap();
        assert_eq!(&f0[..4], &[255, 0, 0, 255]);
        // Same frame index returns None (no redundant upload)
        assert!(stream.frame_for_time(0.02).unwrap().is_none());
        let f1 = stream.frame_for_time(0.11).unwrap().unwrap();
        assert_eq!(&f1[..4], &[0, 255, 0, 255]);

        drop(fs::remove_dir_all(&dir));
    }

    #[test]
    fn probes_seeks_and_streams_real_mp4_via_ffmpeg() {
        let has_ffmpeg = Command::new("ffmpeg")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        let has_ffprobe = Command::new("ffprobe")
            .arg("-version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|s| s.success());
        if !has_ffmpeg || !has_ffprobe {
            return;
        }

        let dir = std::env::temp_dir().join(format!("studio-media-vid-{}", std::process::id()));
        drop(fs::remove_dir_all(&dir));
        fs::create_dir_all(&dir).unwrap();
        let mp4 = dir.join("clip.mp4");

        // Generate a 1-second 32x32 10fps test video with ffmpeg (first half red, second half blue)
        let status = Command::new("ffmpeg")
            .args([
                "-v",
                "error",
                "-y",
                "-f",
                "lavfi",
                "-i",
                "color=c=red:s=32x32:d=0.5:r=10",
                "-f",
                "lavfi",
                "-i",
                "color=c=blue:s=32x32:d=0.5:r=10",
                "-filter_complex",
                "[0:v][1:v]concat=n=2:v=1:a=0[v]",
                "-map",
                "[v]",
                "-c:v",
                "libx264",
                "-pix_fmt",
                "yuv420p",
            ])
            .arg(&mp4)
            .status()
            .expect("ffmpeg must be installed");
        assert!(status.success(), "ffmpeg clip generation failed");

        let media = DynamicMedia::open(&mp4, MediaOptions::default(), 10.0).unwrap();
        assert_eq!(media.dimensions(), (32, 32));
        let early = media.frame_at(0.1).unwrap();
        let late = media.frame_at(0.7).unwrap();
        assert!(
            early.get_pixel(16, 16)[0] > 180,
            "early frame should be red"
        );
        assert!(late.get_pixel(16, 16)[2] > 180, "late frame should be blue");

        let mut stream = media.open_stream(10.0).unwrap();
        let mut decoded = 0_u32;
        let mut saw_red = false;
        let mut saw_blue = false;
        for i in 0..10 {
            if let Some(rgba) = stream.frame_for_time(i as f32 / 10.0).unwrap() {
                decoded += 1;
                if rgba[0] > 180 && rgba[2] < 80 {
                    saw_red = true;
                }
                if rgba[2] > 180 && rgba[0] < 80 {
                    saw_blue = true;
                }
            }
        }
        assert!(decoded >= 8, "expected at least 8 frames, got {decoded}");
        assert!(saw_red && saw_blue, "expected red then blue frames");

        assert_review_frames(&mp4);
        drop(fs::remove_dir_all(&dir));
    }

    fn assert_review_frames(mp4: &Path) {
        // A sparse sheet must show exactly what the render showed, even across a rate
        // conversion, a trim, a loop boundary and a hold past the last presentation timestamp.
        for (looping, start_sec) in [(false, 0.), (true, 0.), (false, 0.15)] {
            let clip = DynamicMedia::open(
                mp4,
                MediaOptions {
                    looping,
                    start_sec,
                    fps: None,
                },
                24.,
            )
            .unwrap();
            let frames = vec![0, 3, 7, 8, 9, 10, 15, 23, 40];
            let mut reference = clip.open_stream(24.).unwrap();
            let mut sampled = clip
                .stream(24., Selection::Samples(frames.clone()))
                .unwrap();
            let mut last = Vec::new();
            let mut displayed = Vec::new();
            for frame in frames {
                let time = frame as f32 / 24.;
                if let Some(rgba) = reference.frame_for_time(time).unwrap() {
                    last = rgba.to_vec();
                }
                if let Some(rgba) = sampled.frame_for_time(time).unwrap() {
                    displayed = rgba.to_vec();
                }
                assert!(displayed == last, "sample disagrees at frame {frame}");
                assert!(sampled.frame_for_time(time).unwrap().is_none());
            }
        }
    }
}
