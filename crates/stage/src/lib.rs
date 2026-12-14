//! A stage is a set of flat surfaces (screenshots, cards, floors) filmed by one orbit camera,
//! with an optional flat overlay drawn over the picture. Every property is a [`Track`] over time,
//! so a film is a pure function of `t`: [`Stage::frame`] returns what the renderer draws for any
//! frame, with no state carried between frames.

mod audio;
pub mod media;
mod motion;
mod overlay;
mod projection;
mod raster;
mod track;

use std::path::{Path, PathBuf};

use image::RgbaImage;
use serde::Deserialize;
use thiserror::Error;

pub use audio::Clip;
pub use media::{
    DynamicMedia, MediaError, MediaKind, MediaOptions, MediaStream, VideoInfo, classify_media_path,
    list_sequence_frames, probe_video,
};
pub use motion::{
    CameraOverride, FrameOverride, MotionStream, MotionTrack, SurfaceOverride,
    validate_override_surfaces,
};
pub use overlay::{
    Click, Cursor, CursorStyle, Font, Marker, Overlay, Rise, Side, Spotlight, Sprite, SpritePaint,
    Text, Underline, WordOrder,
};
pub use projection::{Projection, Ray};
pub use track::{Track, ease_in_out_cubic};

use media::Selection;
use overlay::{Prepare, Prepared};
use raster::Raster;

#[derive(Debug, Error)]
pub enum StageError {
    #[error("invalid render dimensions {width}x{height} (must be at least 64x64)")]
    InvalidDimensions { width: u32, height: u32 },
    #[error("invalid frame rate {0} (must be between 1 and 240)")]
    InvalidFps(u32),
    #[error("invalid duration {0}s (must span at least one frame)")]
    InvalidDuration(f32),
    #[error("cuts[{index}] = {frame} must increase strictly and lie inside 1..{total}")]
    InvalidCut {
        index: usize,
        frame: u32,
        total: u32,
    },
    #[error("{track} has no keys")]
    EmptyTrack { track: String },
    #[error("{track}: key {index} does not come after the key before it")]
    UnorderedKeys { track: String, index: usize },
    #[error("{track} has invalid sample fps (must be finite and > 0)")]
    InvalidTrackFps { track: String },
    #[error("surface '{surface}': textures must start at 0 and rise strictly")]
    UnorderedTextures { surface: String },
    #[error("surface '{surface}': {problem}")]
    InvalidSurface { surface: String, problem: String },
    #[error("shader: {problem}")]
    InvalidShader { problem: String },
    #[error("shader '{path}': {source}")]
    Shader {
        path: PathBuf,
        #[source]
        source: std::io::Error,
    },
    #[error("audio {index}: {problem}")]
    InvalidAudio { index: usize, problem: &'static str },
    #[error("overlay {index}: {problem}")]
    InvalidOverlay { index: usize, problem: String },
    #[error("invalid color '{0}' (expected #rrggbb)")]
    InvalidColor(String),
    #[error("{path}: {source}")]
    Texture {
        path: PathBuf,
        source: Box<dyn std::error::Error + Send + Sync>,
    },
    #[error("media error: {0}")]
    Media(#[from] MediaError),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
}

/// An sRGB `#rrggbb` color.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Color(pub [u8; 3]);

impl Color {
    #[must_use]
    pub fn linear(self) -> [f32; 3] {
        self.0.map(|c| (f32::from(c) / 255.0).powf(2.2))
    }

    #[must_use]
    pub fn hex(self) -> String {
        format!("#{:02x}{:02x}{:02x}", self.0[0], self.0[1], self.0[2])
    }
}

impl<'de> Deserialize<'de> for Color {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let s = String::deserialize(deserializer)?;
        parse_hex(&s).ok_or_else(|| serde::de::Error::custom(StageError::InvalidColor(s)))
    }
}

fn validate_shader<'a>(
    shader: &'a ShaderPass,
    tracks: &mut Vec<(String, &'a Track)>,
) -> Result<(), StageError> {
    let invalid = |problem: &str| StageError::InvalidShader {
        problem: problem.to_owned(),
    };
    if shader.src.as_os_str().is_empty() {
        return Err(invalid("src must be non-empty"));
    }
    if shader.entry.trim().is_empty() {
        return Err(invalid("entry must be non-empty"));
    }
    if shader.params.len() > MAX_SHADER_PARAMS {
        return Err(invalid("at most 64 shader params are supported"));
    }
    for (index, track) in shader.params.iter().enumerate() {
        tracks.push((format!("shader.params[{index}]"), track));
    }
    if let Some(compute) = &shader.compute {
        if compute.entry.trim().is_empty() {
            return Err(invalid("compute.entry must be non-empty"));
        }
        if compute
            .workgroups
            .iter()
            .any(|&g| !(1..=65_535).contains(&g))
        {
            return Err(invalid("compute.workgroups axes must be in 1..=65535"));
        }
        if !(1..=67_108_864).contains(&compute.state_floats) {
            return Err(invalid(
                "compute.state_floats must be in 1..=67108864 (256 MiB)",
            ));
        }
        if !(1..=64).contains(&compute.substeps) {
            return Err(invalid("compute.substeps must be in 1..=64"));
        }
        if compute.warmup_frames > 4096 {
            return Err(invalid("compute.warmup_frames must be at most 4096"));
        }
    }
    Ok(())
}

fn parse_hex(s: &str) -> Option<Color> {
    let hex = s.strip_prefix('#')?.as_bytes();
    if hex.len() != 6 {
        return None;
    }
    let byte = |i: usize| {
        let pair = std::str::from_utf8(hex.get(i..i + 2)?).ok()?;
        u8::from_str_radix(pair, 16).ok()
    };
    Some(Color([byte(0)?, byte(2)?, byte(4)?]))
}

/// The default backdrop.
const WHITE: Color = Color([0xff, 0xff, 0xff]);

#[derive(Debug, Clone, Deserialize)]
#[expect(
    clippy::partial_pub_fields,
    reason = "px_scale is internal state derived solely through Stage::scale"
)]
pub struct Stage {
    #[serde(default = "default_width")]
    pub width: u32,
    #[serde(default = "default_height")]
    pub height: u32,
    #[serde(default = "default_fps")]
    pub fps: u32,
    pub duration_sec: f32,
    /// The first frame of each intentional hard cut. Frame zero starts the film.
    #[serde(default)]
    pub cuts: Vec<u32>,
    /// What the camera sees past every surface.
    #[serde(default = "default_background")]
    pub background: Color,
    pub camera: OrbitCamera,
    /// A pool of light around the camera target; surfaces with `pool` darken outside it.
    #[serde(default)]
    pub pool: Option<Pool>,
    /// Optional custom WGSL fragment (and compute) pass drawn behind surfaces into linear HDR + CoC.
    #[serde(default)]
    pub shader: Option<ShaderPass>,
    pub surfaces: Vec<Surface>,
    /// TTF or OTF files for SVG textures and overlay text, besides the system fonts.
    #[serde(default)]
    pub fonts: Vec<PathBuf>,
    /// Drawn over the picture in screen space, in order, in stage pixels.
    #[serde(default)]
    pub overlay: Vec<Overlay>,
    /// Sounds mixed into the film in stage time.
    #[serde(default)]
    pub audio: Vec<Clip>,
    /// Output pixels per stage pixel, set by [`Stage::scale`].
    #[serde(skip, default = "unit")]
    px_scale: f32,
}

const fn default_width() -> u32 {
    1920
}
const fn default_height() -> u32 {
    1080
}
const fn default_fps() -> u32 {
    24
}
const fn default_background() -> Color {
    WHITE
}
const fn unit() -> f32 {
    1.0
}

/// A camera circling `target`, Y up. Elevation 0 looks level, 90 looks straight down;
/// azimuth 0 looks toward -Z. Roll turns the image around the view axis.
#[derive(Debug, Clone, Deserialize)]
pub struct OrbitCamera {
    pub target: [Track; 3],
    pub distance: Track,
    pub elevation_deg: Track,
    #[serde(default)]
    pub azimuth_deg: Track,
    #[serde(default)]
    pub roll_deg: Track,
    /// 35 mm equivalent focal length; the vertical field of view is `2·atan(10.125 / focal)`.
    #[serde(default = "default_focal")]
    pub focal_mm: Track,
    /// Blur strength. A point at view depth `z` blurs by `aperture · height · |z − focus| / z`
    /// pixels, focusing on the target.
    #[serde(default)]
    pub aperture: Track,
    /// Cap on the blur radius, in pixels at the render height.
    #[serde(default = "default_max_blur")]
    pub max_blur_px: f32,
}

const fn default_focal() -> Track {
    Track::Const(35.0)
}
const fn default_max_blur() -> f32 {
    24.0
}

#[derive(Debug, Clone, Deserialize)]
pub struct Pool {
    /// World units.
    pub radius: Track,
}

/// A flat rectangle positioned in 3D world units.
///
/// Unrotated, it lies in the XY plane facing +Z with its texture upright; `rotation_deg` turns it
/// in X, then Y, then Z order (`[-90, 0, 0]` lays it on the floor with its top edge toward -Z).
#[derive(Debug, Clone, Deserialize)]
pub struct Surface {
    pub name: String,
    /// Width and height.
    pub size: [f32; 2],
    pub position: [Track; 3],
    #[serde(default)]
    pub rotation_deg: [Track; 3],
    #[serde(default = "default_opacity")]
    pub opacity: Track,
    #[serde(default)]
    pub corner_radius: f32,
    /// Width of a soft edge; 0 keeps the edge crisp (antialiased).
    #[serde(default)]
    pub feather: Track,
    /// A hairline just inside the edge.
    #[serde(default)]
    pub edge: Option<Edge>,
    /// How much this surface darkens outside the stage's light pool.
    #[serde(default)]
    pub pool: Option<PoolResponse>,
    #[serde(flatten)]
    pub fill: Fill,
}

const fn default_opacity() -> Track {
    Track::Const(1.0)
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Edge {
    pub color: Color,
    pub width: f32,
}

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct PoolResponse {
    /// Darkening far from the pool, e.g. 0.05.
    pub dim: f32,
    /// Multiplies the pool radius for this surface.
    #[serde(default = "unit")]
    pub spread: f32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(untagged)]
pub enum Fill {
    Color {
        color: Color,
    },
    /// Images shown one after another: each starts at `from` seconds and shows until the next.
    Textures {
        textures: Vec<Variant>,
    },
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Variant {
    #[serde(default)]
    pub from: f32,
    /// A PNG, JPEG, SVG (rasterized at `svg_scale` times its own size), video clip, or image
    /// frame sequence (directory or printf pattern such as `frames/frame_%04d.png`).
    pub src: PathBuf,
    /// Reveal this image over the previous one instead of cutting to it.
    #[serde(default)]
    pub wipe: Option<Wipe>,
    /// A sharper image of one region, used while the camera is close.
    #[serde(default)]
    pub detail: Option<Detail>,
    /// Override frame rate for a video clip or image frame sequence (defaults to stage fps for
    /// sequences and probed fps for videos).
    #[serde(default)]
    pub fps: Option<f32>,
    /// Loop a video clip or image sequence after reaching the end instead of holding the last
    /// frame.
    #[serde(default, rename = "loop")]
    pub looping: bool,
    /// Start offset into a video clip or image sequence, in seconds.
    #[serde(default)]
    pub start_sec: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Wipe {
    pub duration_sec: f32,
    /// The side the new image enters from.
    #[serde(default)]
    pub from: Side,
    /// A colored line riding the boundary.
    #[serde(default)]
    pub caret: Option<Caret>,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Caret {
    pub color: Color,
    pub width: f32,
    /// Strength of the soft glow around the line (0 = none).
    #[serde(default)]
    pub glow: f32,
    #[serde(default)]
    pub glow_radius: f32,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Detail {
    pub src: PathBuf,
    /// `[left, top, right, bottom]` as fractions of the surface, from its top-left corner.
    pub rect: [f32; 4],
    /// Used only while the camera is at most this far from its target, and never mid-wipe.
    pub max_distance: f32,
}

/// Maximum scalar parameters passed into a custom WGSL [`ShaderPass`] (`16 * vec4<f32>`).
pub const MAX_SHADER_PARAMS: usize = 64;

/// Custom WGSL fragment (and optional compute) pass rendered behind stage surfaces into the
/// linear HDR + signed CoC scene target.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct ShaderPass {
    /// Path to a `.wgsl` shader file, resolved relative to the stage JSON.
    pub src: PathBuf,
    /// Fragment entry point name (defaults to `"fs_main"`).
    #[serde(default = "default_shader_entry")]
    pub entry: String,
    /// Optional compute simulation pass executed before the fragment pass each frame.
    #[serde(default)]
    pub compute: Option<ComputePass>,
    /// Up to [`MAX_SHADER_PARAMS`] scalar tracks packed into `studio.params: array<vec4<f32>, 16>`.
    #[serde(default)]
    pub params: Vec<Track>,
}

/// Optional stateful compute pass dispatched before the stage shader fragment pass.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct ComputePass {
    /// Compute entry point name (defaults to `"cs_main"`).
    #[serde(default = "default_compute_entry")]
    pub entry: String,
    /// Workgroup dispatch counts `[x, y, z]`. Each axis must be in `1..=65535`.
    pub workgroups: [u32; 3],
    /// Number of `f32` elements allocated in the zero-initialized persistent storage buffer at
    /// `@group(0) @binding(1)` (defaults to `1024`).
    #[serde(default = "default_state_floats")]
    pub state_floats: u32,
    /// Compute dispatches per frame (defaults to `1`, maximum `64`).
    #[serde(default = "default_substeps")]
    pub substeps: u32,
    /// Pre-roll frames simulated before frame 0 (defaults to `0`, maximum `4096`).
    #[serde(default)]
    pub warmup_frames: u32,
}

fn default_shader_entry() -> String {
    "fs_main".to_owned()
}
fn default_compute_entry() -> String {
    "cs_main".to_owned()
}
const fn default_state_floats() -> u32 {
    1024
}
const fn default_substeps() -> u32 {
    1
}

/// Loaded WGSL source and execution settings for [`Stage::shader`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedShader {
    pub source: String,
    pub entry: String,
    pub compute: Option<ComputePass>,
}

/// Everything the renderer draws for one frame.
#[derive(Debug, Clone, PartialEq)]
pub struct Frame {
    pub index: u32,
    pub time: f32,
    pub dt: f32,
    pub view: View,
    pub quads: Vec<Quad>,
    pub sprites: Vec<Sprite>,
    pub shader_params: Vec<f32>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct View {
    pub position: [f32; 3],
    pub right: [f32; 3],
    pub up: [f32; 3],
    pub forward: [f32; 3],
    pub tan_half_vfov: f32,
    pub aspect: f32,
    pub near: f32,
    pub far: f32,
    /// View depth in focus (the camera's distance to its target).
    pub focus: f32,
    /// Signed blur in pixels is `(z − focus) / z · coc_scale`, clamped to `max_blur_px`.
    pub coc_scale: f32,
    pub max_blur_px: f32,
    /// The light pool's center and radius.
    pub pool: Option<([f32; 3], f32)>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Quad {
    pub surface: usize,
    pub paint: Paint,
    pub center: [f32; 3],
    /// From the center to the right edge.
    pub half_u: [f32; 3],
    /// From the center to the top edge.
    pub half_v: [f32; 3],
    pub opacity: f32,
    pub corner_radius: f32,
    pub feather: f32,
    /// Linear color and width.
    pub edge: Option<([f32; 3], f32)>,
    /// Dim and spread.
    pub pool: Option<(f32, f32)>,
    pub wipe: Option<WipeState>,
    /// The detail patch's rect, when it is in use this frame.
    pub detail: Option<[f32; 4]>,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Paint {
    /// Linear RGB.
    Color([f32; 3]),
    /// Index into [`Assets::bindings`].
    Texture(usize),
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WipeState {
    /// Horizontal position of the boundary, 0 at the left edge and 1 at the right.
    pub boundary: f32,
    /// The side showing the new image.
    pub from: Side,
    /// Linear color, width, glow and glow radius.
    pub caret: Option<([f32; 3], f32, f32, f32)>,
}

/// Images a textured draw samples: the previous image (for wipes), the current one, and an
/// optional detail patch. Each is an index into [`Assets::images`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Binding {
    pub previous: usize,
    pub current: usize,
    pub detail: Option<usize>,
}

#[derive(Debug, Clone)]
pub(crate) struct DynamicImageSlot {
    pub image_index: usize,
    pub from_sec: f32,
    pub media: DynamicMedia,
}

impl DynamicImageSlot {
    fn local_frame(&self, frame: u32, fps: f32) -> Option<u64> {
        // Match the f32 clock used by Stage::frame and MediaStream::frame_for_time.
        let time = frame as f32 / fps - self.from_sec;
        (time >= 0.).then(|| (time * fps).round() as u64)
    }
}

/// Active sequential decoders for every video clip and image frame sequence in [`Assets`].
#[derive(Debug)]
pub struct DynamicStageMedia {
    streams: Vec<(usize, f32, MediaStream)>,
}

impl DynamicStageMedia {
    /// Advances every dynamic media stream to `time_sec` and invokes `on_update(image_index, rgba)`
    /// for each texture whose pixels changed this frame.
    ///
    /// # Errors
    ///
    /// Returns any [`MediaError`] from decoding or any error raised by `on_update`.
    pub fn for_each_update<E, F>(&mut self, time_sec: f32, mut on_update: F) -> Result<(), E>
    where
        E: From<MediaError>,
        F: FnMut(usize, &[u8]) -> Result<(), E>,
    {
        for (image_index, from_sec, stream) in &mut self.streams {
            if let Some(rgba) = stream.frame_for_time(time_sec - *from_sec)? {
                on_update(*image_index, rgba)?;
            }
        }
        Ok(())
    }
}

/// Decoded images and the layout of everything that uses them.
#[derive(Debug)]
#[expect(
    clippy::partial_pub_fields,
    reason = "slots, overlay, and dynamic hold private precomputed indices while images and bindings are consumed by the renderer"
)]
pub struct Assets {
    pub images: Vec<RgbaImage>,
    pub bindings: Vec<Binding>,
    /// Loaded WGSL shader source and compute configuration, when [`Stage::shader`] is set.
    pub shader: Option<PreparedShader>,
    /// `slots[surface][variant]` indexes `bindings`.
    slots: Vec<Vec<usize>>,
    overlay: Vec<Prepared>,
    dynamic: Vec<DynamicImageSlot>,
}

impl Assets {
    /// Bounds of the visible ink on a settled text line in output pixels.
    /// Returns none for other overlay types or a line with no rasterized glyphs.
    #[must_use]
    pub fn text_ink(&self, overlay: usize) -> Option<[f32; 4]> {
        if let Some(Prepared::Text { ink, .. }) = self.overlay.get(overlay) {
            return *ink;
        }
        None
    }

    /// The most overlay sprites any frame can draw.
    #[must_use]
    pub fn max_sprites(&self) -> usize {
        self.overlay.iter().map(Prepared::max_sprites).sum()
    }

    /// Whether any surface or overlay references a video clip or image frame sequence.
    #[must_use]
    pub const fn has_dynamic_media(&self) -> bool {
        !self.dynamic.is_empty()
    }

    /// True if the GPU slot can differ from its initial image after a frame update.
    #[must_use]
    pub fn is_dynamic(&self, index: usize) -> bool {
        self.dynamic.iter().any(|slot| slot.image_index == index)
    }

    /// Decodes every dynamic texture at `time_sec` for random-access review frames (`--at`).
    ///
    /// # Errors
    ///
    /// Returns [`StageError::Media`] if seeking or decoding any video or frame sequence fails.
    pub fn sample_dynamic_at(&self, time_sec: f32) -> Result<Vec<(usize, RgbaImage)>, StageError> {
        let mut updates = Vec::with_capacity(self.dynamic.len());
        for slot in &self.dynamic {
            let local_t = (time_sec - slot.from_sec).max(0.0);
            let img = slot.media.frame_at(local_t)?;
            updates.push((slot.image_index, img));
        }
        Ok(updates)
    }

    /// Opens sequential decoders for every dynamic surface or overlay media source.
    ///
    /// # Errors
    ///
    /// Returns [`StageError::Media`] if spawning `ffmpeg` fails.
    pub fn open_dynamic_streams(&self, stage_fps: f32) -> Result<DynamicStageMedia, StageError> {
        self.streams(stage_fps, |_| Some(Selection::All))
    }

    /// Stream a contiguous export range, keeping the stage clock absolute.
    ///
    /// # Errors
    ///
    /// Returns [`StageError::Media`] if spawning `ffmpeg` fails.
    pub fn open_range_streams(
        &self,
        stage_fps: f32,
        frames: std::ops::Range<u32>,
    ) -> Result<DynamicStageMedia, StageError> {
        let start = frames.start;
        let end = frames.last();
        self.streams(stage_fps, |slot| {
            let last = slot.local_frame(end?, stage_fps)?;
            let first = slot.local_frame(start, stage_fps).unwrap_or_default();
            Some(if first == 0 || last >= i64::MAX as u64 {
                Selection::All
            } else {
                Selection::Range(first..last + 1)
            })
        })
    }

    /// Stream contact sheet samples, skipping RGBA conversion between samples where possible.
    /// Advance the returned streams in chronological order, at the same frames used here.
    ///
    /// # Errors
    ///
    /// Returns [`StageError::Media`] if spawning `ffmpeg` fails.
    pub fn open_review_streams(
        &self,
        stage_fps: f32,
        frames: &[u32],
    ) -> Result<DynamicStageMedia, StageError> {
        self.streams(stage_fps, |slot| {
            let mut indices: Vec<_> = frames
                .iter()
                .filter_map(|&f| slot.local_frame(f, stage_fps))
                .collect();
            indices.sort_unstable();
            indices.dedup();
            (!indices.is_empty()).then_some(Selection::Samples(indices))
        })
    }

    fn streams(
        &self,
        stage_fps: f32,
        select: impl Fn(&DynamicImageSlot) -> Option<Selection>,
    ) -> Result<DynamicStageMedia, StageError> {
        let mut streams = Vec::with_capacity(self.dynamic.len());
        for slot in &self.dynamic {
            let Some(selection) = select(slot) else {
                continue;
            };
            let stream = slot.media.stream(stage_fps, selection)?;
            streams.push((slot.image_index, slot.from_sec, stream));
        }
        Ok(DynamicStageMedia { streams })
    }
}

impl Stage {
    /// Reads, deserializes, and validates a stage JSON file from `path`.
    ///
    /// # Errors
    ///
    /// Returns [`StageError`] if reading or parsing fails, or if [`Stage::validate`] rejects the
    /// stage definition.
    pub fn load(path: &Path) -> Result<Self, StageError> {
        let stage: Self = serde_json::from_str(&std::fs::read_to_string(path)?)?;
        stage.validate()?;
        Ok(stage)
    }

    /// Renders at `factor` times the stage's size: pixels, blur and the overlay grow with it.
    pub fn scale(&mut self, factor: f32) {
        self.width = (self.width as f32 * factor).round() as u32;
        self.height = (self.height as f32 * factor).round() as u32;
        self.camera.max_blur_px *= factor;
        self.px_scale *= factor;
    }

    /// Validates dimensions, FPS, duration, surfaces, tracks, and overlay items.
    ///
    /// # Errors
    ///
    /// Returns [`StageError`] describing the first invalid dimension, surface, texture, overlay,
    /// or track encountered.
    pub fn validate(&self) -> Result<(), StageError> {
        self.validate_timing()?;
        let cam = &self.camera;
        let mut tracks: Vec<(String, &Track)> = vec![
            ("camera.target[0]".into(), &cam.target[0]),
            ("camera.target[1]".into(), &cam.target[1]),
            ("camera.target[2]".into(), &cam.target[2]),
            ("camera.distance".into(), &cam.distance),
            ("camera.elevation_deg".into(), &cam.elevation_deg),
            ("camera.azimuth_deg".into(), &cam.azimuth_deg),
            ("camera.roll_deg".into(), &cam.roll_deg),
            ("camera.focal_mm".into(), &cam.focal_mm),
            ("camera.aperture".into(), &cam.aperture),
        ];
        if let Some(pool) = &self.pool {
            tracks.push(("pool.radius".into(), &pool.radius));
        }
        if let Some(shader) = &self.shader {
            validate_shader(shader, &mut tracks)?;
        }
        for s in &self.surfaces {
            let invalid = |problem: &str| StageError::InvalidSurface {
                surface: s.name.clone(),
                problem: problem.to_owned(),
            };
            if s.size.iter().any(|v| v.is_nan() || *v <= 0.0) {
                return Err(invalid("size must be positive"));
            }
            if s.corner_radius < 0.0 || s.corner_radius * 2.0 > s.size[0].min(s.size[1]) {
                return Err(invalid("corner_radius must fit the surface"));
            }
            if let Fill::Textures { textures } = &s.fill {
                let starts_at_zero = textures.first().is_some_and(|v| v.from == 0.0);
                if !starts_at_zero || textures.windows(2).any(|w| w[1].from <= w[0].from) {
                    return Err(StageError::UnorderedTextures {
                        surface: s.name.clone(),
                    });
                }
                for v in textures {
                    if v.wipe
                        .is_some_and(|w| w.duration_sec.is_nan() || w.duration_sec <= 0.0)
                    {
                        return Err(invalid("wipe duration must be positive"));
                    }
                    if let Some(d) = &v.detail {
                        let [left, top, right, bottom] = d.rect;
                        if !(0.0 <= left
                            && left < right
                            && right <= 1.0
                            && 0.0 <= top
                            && top < bottom
                            && bottom <= 1.0)
                        {
                            return Err(invalid("detail rect must lie inside the surface"));
                        }
                    }
                }
            }
            for (axis, track) in s.position.iter().enumerate() {
                tracks.push((format!("surface '{}'.position[{axis}]", s.name), track));
            }
            for (axis, track) in s.rotation_deg.iter().enumerate() {
                tracks.push((format!("surface '{}'.rotation_deg[{axis}]", s.name), track));
            }
            tracks.push((format!("surface '{}'.opacity", s.name), &s.opacity));
            tracks.push((format!("surface '{}'.feather", s.name), &s.feather));
        }
        for (index, clip) in self.audio.iter().enumerate() {
            clip.validate(index)?;
        }
        for (i, o) in self.overlay.iter().enumerate() {
            o.validate(i)?;
            o.collect_tracks(i, &mut tracks);
        }
        for (name, track) in tracks {
            if track.is_empty() {
                return Err(StageError::EmptyTrack { track: name });
            }
            if track.has_invalid_fps() {
                return Err(StageError::InvalidTrackFps { track: name });
            }
            if let Some(index) = track.unordered_key() {
                return Err(StageError::UnorderedKeys { track: name, index });
            }
        }
        Ok(())
    }

    fn validate_timing(&self) -> Result<(), StageError> {
        if self.width < 64 || self.height < 64 {
            return Err(StageError::InvalidDimensions {
                width: self.width,
                height: self.height,
            });
        }
        if !(1..=240).contains(&self.fps) {
            return Err(StageError::InvalidFps(self.fps));
        }
        let total = self.total_frames();
        if !self.duration_sec.is_finite() || total == 0 || total == u32::MAX {
            return Err(StageError::InvalidDuration(self.duration_sec));
        }
        let mut previous = 0;
        for (index, &frame) in self.cuts.iter().enumerate() {
            if frame <= previous || frame >= total {
                return Err(StageError::InvalidCut {
                    index,
                    frame,
                    total,
                });
            }
            previous = frame;
        }
        Ok(())
    }

    #[must_use]
    pub fn total_frames(&self) -> u32 {
        (self.duration_sec * self.fps as f32).round() as u32
    }

    /// Whether a previous preparation is reusable with unchanged files and SVG scale.
    /// Camera, light and surface transforms are evaluated after preparation.
    #[must_use]
    pub fn shares_assets(&self, previous: &Self) -> bool {
        self.width == previous.width
            && self.height == previous.height
            && self.fps == previous.fps
            && self.px_scale.to_bits() == previous.px_scale.to_bits()
            && self.fonts == previous.fonts
            && self.overlay == previous.overlay
            && self.shader.as_ref().map(|s| (&s.src, &s.entry, &s.compute))
                == previous
                    .shader
                    .as_ref()
                    .map(|s| (&s.src, &s.entry, &s.compute))
            && self
                .surfaces
                .iter()
                .map(|s| &s.fill)
                .eq(previous.surfaces.iter().map(|s| &s.fill))
    }

    /// Decodes every distinct image once (in parallel), probes any video clips or frame sequences,
    /// rasterizes SVGs (surface SVGs at `svg_scale` times their size), and lays out the overlay.
    /// Relative paths resolve against `base`.
    ///
    /// # Errors
    ///
    /// Returns [`StageError`] if any font, texture image, video, sequence, SVG, or overlay element
    /// fails to load or rasterize.
    #[expect(
        clippy::too_many_lines,
        reason = "collects static and dynamic surface textures, decodes in parallel, and prepares overlays"
    )]
    pub fn prepare(&self, base: &Path, svg_scale: f32) -> Result<Assets, StageError> {
        #[derive(PartialEq)]
        enum SourceEntry {
            Static(PathBuf),
            Dynamic {
                path: PathBuf,
                from_sec: f32,
                fps: Option<f32>,
                looping: bool,
                start_sec: f32,
            },
        }

        let raster = Raster::new(base, &self.fonts)?;
        let mut entries: Vec<SourceEntry> = Vec::new();
        let mut index_of = |entry: SourceEntry| {
            entries.iter().position(|e| *e == entry).unwrap_or_else(|| {
                entries.push(entry);
                entries.len() - 1
            })
        };

        let mut bindings = Vec::new();
        let slots = self
            .surfaces
            .iter()
            .map(|surface| match &surface.fill {
                Fill::Color { .. } => Vec::new(),
                Fill::Textures { textures } => {
                    let mut previous = None;
                    textures
                        .iter()
                        .map(|v| {
                            let path = base.join(&v.src);
                            let entry = match classify_media_path(&path) {
                                MediaKind::Static => SourceEntry::Static(path),
                                MediaKind::Video | MediaKind::Sequence => SourceEntry::Dynamic {
                                    path,
                                    from_sec: v.from,
                                    fps: v.fps,
                                    looping: v.looping,
                                    start_sec: v.start_sec,
                                },
                            };
                            let current = index_of(entry);
                            let detail = v
                                .detail
                                .as_ref()
                                .map(|d| index_of(SourceEntry::Static(base.join(&d.src))));
                            bindings.push(Binding {
                                previous: previous.unwrap_or(current),
                                current,
                                detail,
                            });
                            previous = Some(current);
                            bindings.len() - 1
                        })
                        .collect()
                }
            })
            .collect();

        let static_indices: Vec<(usize, PathBuf)> = entries
            .iter()
            .enumerate()
            .filter_map(|(i, e)| match e {
                SourceEntry::Static(p) => Some((i, p.clone())),
                SourceEntry::Dynamic { .. } => None,
            })
            .collect();
        let static_paths: Vec<PathBuf> = static_indices.iter().map(|(_, p)| p.clone()).collect();
        let static_decoded = decode_all(&raster, &static_paths, svg_scale)?;

        let mut images: Vec<Option<RgbaImage>> = vec![None; entries.len()];
        for ((idx, _), img) in static_indices.into_iter().zip(static_decoded) {
            images[idx] = Some(img);
        }

        let mut dynamic = Vec::new();
        for (idx, entry) in entries.into_iter().enumerate() {
            if let SourceEntry::Dynamic {
                path,
                from_sec,
                fps,
                looping,
                start_sec,
            } = entry
            {
                let media = DynamicMedia::open(
                    &path,
                    MediaOptions {
                        fps,
                        looping,
                        start_sec,
                    },
                    self.fps as f32,
                )?;
                let first = media.frame_at(0.0)?;
                images[idx] = Some(first);
                dynamic.push(DynamicImageSlot {
                    image_index: idx,
                    from_sec,
                    media,
                });
            }
        }

        let mut images: Vec<RgbaImage> = images
            .into_iter()
            .map(|img| {
                img.ok_or_else(|| StageError::Texture {
                    path: PathBuf::new(),
                    source: "missing decoded texture".into(),
                })
            })
            .collect::<Result<_, _>>()?;

        let prepare = Prepare {
            raster: &raster,
            base,
            scale: self.px_scale,
            width: self.width as f32 / self.px_scale,
            height: self.height as f32 / self.px_scale,
            fps: self.fps as f32,
        };
        let overlay = self
            .overlay
            .iter()
            .enumerate()
            .map(|(i, o)| {
                o.prepare(&prepare, &mut images, &mut dynamic).map_err(|e| {
                    StageError::InvalidOverlay {
                        index: i,
                        problem: e.to_string(),
                    }
                })
            })
            .collect::<Result<_, _>>()?;
        let shader = self
            .shader
            .as_ref()
            .map(|pass| {
                let path = base.join(&pass.src);
                let source = std::fs::read_to_string(&path)
                    .map_err(|source| StageError::Shader { path, source })?;
                Ok::<_, StageError>(PreparedShader {
                    source,
                    entry: pass.entry.clone(),
                    compute: pass.compute.clone(),
                })
            })
            .transpose()?;
        Ok(Assets {
            images,
            bindings,
            shader,
            slots,
            overlay,
            dynamic,
        })
    }

    #[must_use]
    pub fn frame(&self, index: u32, assets: &Assets) -> Frame {
        self.frame_with_override(index, assets, None)
    }

    /// Sprites grouped by their source overlay. Empty entries are hidden at this frame.
    #[must_use]
    pub fn sprites_at(&self, index: u32, assets: &Assets) -> Vec<Vec<Sprite>> {
        assets
            .overlay
            .iter()
            .map(|item| {
                let mut sprites = Vec::new();
                item.sprites(index, self.fps, self.px_scale, &mut sprites);
                sprites
            })
            .collect()
    }

    /// Evaluates frame `index`, optionally applying per-frame camera and surface overrides from a
    /// [`FrameOverride`] stream.
    #[must_use]
    pub fn frame_with_override(
        &self,
        index: u32,
        assets: &Assets,
        overrides: Option<&FrameOverride>,
    ) -> Frame {
        let t = index as f32 / self.fps as f32;
        let view = self.view_at_frame(index, overrides.and_then(|o| o.camera.as_ref()));
        let quads = self
            .surfaces
            .iter()
            .enumerate()
            .map(|(i, s)| {
                let ov = overrides.and_then(|o| o.surfaces.get(&s.name));
                self.quad(i, s, index, t, &view, assets, ov)
            })
            .collect();
        let mut sprites = Vec::new();
        for item in &assets.overlay {
            item.sprites(index, self.fps, self.px_scale, &mut sprites);
        }
        let shader_params = overrides
            .and_then(|o| o.shader_params.clone())
            .unwrap_or_else(|| {
                self.shader.as_ref().map_or_default(|s| {
                    s.params
                        .iter()
                        .map(|track| track.at_frame(index, self.fps))
                        .collect()
                })
            });
        Frame {
            index,
            time: t,
            dt: 1.0 / self.fps as f32,
            view,
            quads,
            sprites,
            shader_params,
        }
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "evaluates one surface quad from frame index, view, prepared assets, and optional override"
    )]
    fn quad(
        &self,
        i: usize,
        s: &Surface,
        index: u32,
        t: f32,
        view: &View,
        assets: &Assets,
        ov: Option<&SurfaceOverride>,
    ) -> Quad {
        let (paint, wipe, detail) = match &s.fill {
            Fill::Color { color } => (Paint::Color(color.linear()), None, None),
            Fill::Textures { textures } => {
                let shown = textures.partition_point(|v| v.from <= t).saturating_sub(1);
                let variant = &textures[shown];
                let wipe = variant.wipe.and_then(|w| {
                    let k = (t - variant.from) / w.duration_sec;
                    (k < 1.0).then(|| {
                        let k = ease_in_out_cubic(k);
                        WipeState {
                            boundary: match w.from {
                                Side::Right => 1.0 - k,
                                Side::Left => k,
                            },
                            from: w.from,
                            caret: w
                                .caret
                                .map(|c| (c.color.linear(), c.width, c.glow, c.glow_radius)),
                        }
                    })
                });
                let detail = variant
                    .detail
                    .as_ref()
                    .filter(|d| wipe.is_none() && view.focus <= d.max_distance)
                    .map(|d| d.rect);
                (Paint::Texture(assets.slots[i][shown]), wipe, detail)
            }
        };
        let fps = self.fps;
        let rot_deg = ov
            .and_then(|o| o.rotation_deg)
            .unwrap_or_else(|| std::array::from_fn(|a| s.rotation_deg[a].at_frame(index, fps)));
        let r = rotation(rot_deg);
        let size = ov.and_then(|o| o.size).unwrap_or(s.size);
        let center = ov
            .and_then(|o| o.position)
            .unwrap_or_else(|| std::array::from_fn(|a| s.position[a].at_frame(index, fps)));
        let opacity = ov
            .and_then(|o| o.opacity)
            .unwrap_or_else(|| s.opacity.at_frame(index, fps))
            .clamp(0.0, 1.0);
        let feather = ov
            .and_then(|o| o.feather)
            .unwrap_or_else(|| s.feather.at_frame(index, fps))
            .max(0.0);
        Quad {
            surface: i,
            paint,
            center,
            half_u: scale(r[0], size[0] / 2.0),
            half_v: scale(r[1], size[1] / 2.0),
            opacity,
            corner_radius: s.corner_radius,
            feather,
            edge: s.edge.map(|e| (e.color.linear(), e.width)),
            pool: s.pool.map(|p| (p.dim, p.spread)),
            wipe,
            detail,
        }
    }

    #[must_use]
    pub fn view_at(&self, t: f32) -> View {
        let c = &self.camera;
        let target = c.target.clone().map(|v| v.at(t));
        self.build_view(
            target,
            c.distance.at(t),
            c.elevation_deg.at(t),
            c.azimuth_deg.at(t),
            c.roll_deg.at(t),
            c.focal_mm.at(t),
            c.aperture.at(t),
            self.pool.as_ref().map(|p| p.radius.at(t)),
        )
    }

    /// Evaluates the orbit camera for discrete frame `index`, applying optional per-frame
    /// [`CameraOverride`] values.
    #[must_use]
    pub fn view_at_frame(&self, index: u32, ov: Option<&CameraOverride>) -> View {
        let c = &self.camera;
        let fps = self.fps;
        let target = ov
            .and_then(|o| o.target)
            .unwrap_or_else(|| std::array::from_fn(|a| c.target[a].at_frame(index, fps)));
        let distance = ov
            .and_then(|o| o.distance)
            .unwrap_or_else(|| c.distance.at_frame(index, fps));
        let elevation = ov
            .and_then(|o| o.elevation_deg)
            .unwrap_or_else(|| c.elevation_deg.at_frame(index, fps));
        let azimuth = ov
            .and_then(|o| o.azimuth_deg)
            .unwrap_or_else(|| c.azimuth_deg.at_frame(index, fps));
        let roll = ov
            .and_then(|o| o.roll_deg)
            .unwrap_or_else(|| c.roll_deg.at_frame(index, fps));
        let focal = ov
            .and_then(|o| o.focal_mm)
            .unwrap_or_else(|| c.focal_mm.at_frame(index, fps));
        let aperture = ov
            .and_then(|o| o.aperture)
            .unwrap_or_else(|| c.aperture.at_frame(index, fps));
        let pool_radius = ov
            .and_then(|o| o.pool_radius)
            .or_else(|| self.pool.as_ref().map(|p| p.radius.at_frame(index, fps)));
        self.build_view(
            target,
            distance,
            elevation,
            azimuth,
            roll,
            focal,
            aperture,
            pool_radius,
        )
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "constructs View from the orbit camera's eight evaluated scalar/vector parameters"
    )]
    fn build_view(
        &self,
        target: [f32; 3],
        distance: f32,
        elevation_deg: f32,
        azimuth_deg: f32,
        roll_deg: f32,
        focal_mm: f32,
        aperture: f32,
        pool_radius: Option<f32>,
    ) -> View {
        let distance = distance.max(1e-3);
        let el = elevation_deg.to_radians();
        let az = azimuth_deg.to_radians();
        let roll = roll_deg.to_radians();

        let offset = [
            distance * el.cos() * az.sin(),
            distance * el.sin(),
            distance * el.cos() * az.cos(),
        ];
        let position = add(target, offset);
        let forward = normalize(scale(offset, -1.0));
        let right0 = normalize(cross(forward, [0.0, 1.0, 0.0]));
        let up0 = cross(right0, forward);
        let (sin_r, cos_r) = roll.sin_cos();
        let right = add(scale(right0, cos_r), scale(up0, sin_r));
        let up = add(scale(right0, -sin_r), scale(up0, cos_r));

        View {
            position,
            right,
            up,
            forward,
            tan_half_vfov: 10.125 / focal_mm.max(1.0),
            aspect: self.width as f32 / self.height as f32,
            near: (distance * 0.05).max(0.02),
            far: distance * 6.0 + 60.0,
            focus: distance,
            coc_scale: aperture.max(0.0) * self.height as f32,
            max_blur_px: self.camera.max_blur_px,
            pool: pool_radius.map(|r| (target, r.max(1e-3))),
        }
    }
}

fn decode_all(
    raster: &Raster,
    paths: &[PathBuf],
    svg_scale: f32,
) -> Result<Vec<RgbaImage>, StageError> {
    let workers = std::thread::available_parallelism().map_or(4, std::num::NonZero::get);
    let chunk = paths.len().div_ceil(workers).max(1);
    let decoded: Vec<Result<RgbaImage, StageError>> = std::thread::scope(|scope| {
        #[expect(
            clippy::needless_collect,
            reason = "spawn every worker thread before joining so batches decode in parallel"
        )]
        let handles: Vec<_> = paths
            .chunks(chunk)
            .map(|batch| {
                scope.spawn(move || {
                    batch
                        .iter()
                        .map(|path| {
                            raster
                                .file(path, svg_scale)
                                .map_err(|source| StageError::Texture {
                                    path: path.clone(),
                                    source,
                                })
                        })
                        .collect::<Vec<_>>()
                })
            })
            .collect();
        handles
            .into_iter()
            .flat_map(|h| {
                h.join().unwrap_or_else(|_| {
                    vec![Err(StageError::Texture {
                        path: PathBuf::new(),
                        source: "texture decode thread panicked".into(),
                    })]
                })
            })
            .collect()
    });
    decoded.into_iter().collect()
}

/// Columns of `Rx · Ry · Rz`: where the local X, Y and Z axes point after the rotation.
fn rotation(deg: [f32; 3]) -> [[f32; 3]; 3] {
    let [(sx, cx), (sy, cy), (sz, cz)] = deg.map(|d| d.to_radians().sin_cos());
    [
        [cy * cz, cx * sz + sx * sy * cz, sx * sz - cx * sy * cz],
        [-cy * sz, cx * cz - sx * sy * sz, sx * cz + cx * sy * sz],
        [sy, -sx * cy, cx * cy],
    ]
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}
fn scale(a: [f32; 3], s: f32) -> [f32; 3] {
    a.map(|v| v * s)
}
fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}
fn cross(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}
fn normalize(a: [f32; 3]) -> [f32; 3] {
    scale(a, 1.0 / dot(a, a).sqrt().max(1e-12))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stage(json: &str) -> Stage {
        let stage: Stage = serde_json::from_str(json).unwrap();
        stage.validate().unwrap();
        stage
    }

    const TWO_PAGES: &str = r##"{
        "duration_sec": 4,
        "camera": {
            "target": [[[0, 0], [2, 3]], 0, 0],
            "distance": 5, "elevation_deg": 60, "aperture": 0.02
        },
        "surfaces": [
            { "name": "floor", "size": [40, 40], "position": [0, -0.01, 0],
              "rotation_deg": [-90, 0, 0], "color": "#ffffff" },
            { "name": "page", "size": [14.4, 9], "position": [0, 0, 0],
              "rotation_deg": [-90, 0, 0],
              "textures": [
                { "src": "en.png", "detail": { "src": "en.4x.png", "rect": [0, 0, 0.2, 0.6], "max_distance": 4 } },
                { "from": 2.5, "src": "ar.png", "wipe": { "duration_sec": 1, "from": "right" } }
              ] }
        ]
    }"##;

    /// Assets with no pixels, for tests of frame logic: binding `b` is variant `b` of the page.
    fn assets() -> Assets {
        Assets {
            images: Vec::new(),
            bindings: Vec::new(),
            shader: None,
            slots: vec![vec![], vec![0, 1]],
            overlay: Vec::new(),
            dynamic: Vec::new(),
        }
    }

    fn project(view: &View, p: [f32; 3]) -> (f32, f32, f32) {
        let d = [
            p[0] - view.position[0],
            p[1] - view.position[1],
            p[2] - view.position[2],
        ];
        let z = dot(d, view.forward);
        (
            dot(d, view.right) / z / (view.tan_half_vfov * view.aspect),
            dot(d, view.up) / z / view.tan_half_vfov,
            z,
        )
    }

    #[test]
    fn camera_looks_at_its_target_from_the_orbit_position() {
        let s = stage(TWO_PAGES);
        let view = s.view_at(2.0);
        let (x, y, z) = project(&view, [3.0, 0.0, 0.0]);
        assert!(
            x.abs() < 1e-5 && y.abs() < 1e-5,
            "target projects to the center"
        );
        assert!((z - 5.0).abs() < 1e-4, "target sits at the focus distance");
        assert!((view.position[1] - 5.0 * 60_f32.to_radians().sin()).abs() < 1e-5);
        let (x_right, ..) = project(&view, [4.0, 0.0, 0.0]);
        assert!(x_right > 0.0, "+X appears right of center at azimuth 0");
        let (_, y_far, _) = project(&view, [3.0, 0.0, -1.0]);
        assert!(y_far > 0.0, "-Z appears above center when looking down");
    }

    #[test]
    fn positive_roll_moves_points_right_of_center_below_it() {
        let mut s = stage(TWO_PAGES);
        s.camera.roll_deg = Track::Const(90.0);
        let view = s.view_at(2.0);
        let (x, y, _) = project(&view, [4.0, 0.0, 0.0]);
        assert!(
            x.abs() < 1e-4 && y < 0.0,
            "a point right of center rolls below it: ({x}, {y})"
        );
    }

    #[test]
    fn a_floor_surface_lays_its_top_edge_toward_negative_z() {
        let s = stage(TWO_PAGES);
        let quad = s.frame(0, &assets()).quads[1];
        assert!((quad.half_u[0] - 7.2).abs() < 1e-5);
        assert!(quad.half_v[1].abs() < 1e-5 && (quad.half_v[2] + 4.5).abs() < 1e-5);
    }

    #[test]
    fn shows_each_texture_from_its_start_time() {
        let s = stage(TWO_PAGES);
        let a = assets();
        let at = |frame| s.frame(frame, &a).quads[1].paint;
        assert_eq!(at(0), Paint::Texture(0));
        assert_eq!(at(59), Paint::Texture(0));
        assert_eq!(at(60), Paint::Texture(1));
        assert_eq!(s.frame(0, &a).quads[0].paint, Paint::Color(WHITE.linear()));
    }

    #[test]
    fn a_wipe_moves_its_boundary_from_the_entry_side_then_ends() {
        let s = stage(TWO_PAGES);
        let a = assets();
        let wipe = |frame| s.frame(frame, &a).quads[1].wipe;
        let start = wipe(60).expect("wiping at 2.5s");
        assert_eq!((start.boundary, start.from), (1.0, Side::Right));
        let mid = wipe(72).expect("wiping at 3s");
        assert!((mid.boundary - 0.5).abs() < 1e-5, "halfway at half time");
        assert_eq!(wipe(84), None, "done after 1s");
    }

    #[test]
    fn detail_is_used_only_close_up() {
        let mut s = stage(TWO_PAGES);
        let a = assets();
        s.camera.distance = Track::Const(3.0);
        assert_eq!(s.frame(0, &a).quads[1].detail, Some([0.0, 0.0, 0.2, 0.6]));
        s.camera.distance = Track::Const(6.0);
        assert_eq!(s.frame(0, &a).quads[1].detail, None);
    }

    #[test]
    fn scaling_grows_pixels_blur_and_overlay() {
        let mut s = stage(TWO_PAGES);
        s.scale(2.0);
        assert_eq!((s.width, s.height), (3840, 2160));
        assert_eq!(s.camera.max_blur_px, 48.0);
        assert_eq!(s.px_scale, 2.0);
        assert!((s.view_at(0.0).coc_scale - 0.02 * 2160.0).abs() < 1e-3);
    }

    #[test]
    fn rejects_keys_out_of_order_textures_not_starting_at_zero_and_bad_details() {
        let unordered = TWO_PAGES.replace("[[0, 0], [2, 3]]", "[[2, 0], [1, 3]]");
        let unordered_stage: Stage = serde_json::from_str(&unordered).unwrap();
        assert!(matches!(
            unordered_stage.validate(),
            Err(StageError::UnorderedKeys { index: 1, .. })
        ));

        let late = TWO_PAGES.replace(r#"{ "src": "en.png","#, r#"{ "from": 1, "src": "en.png","#);
        let late_stage: Stage = serde_json::from_str(&late).unwrap();
        assert!(matches!(
            late_stage.validate(),
            Err(StageError::UnorderedTextures { .. })
        ));

        let outside = TWO_PAGES.replace("[0, 0, 0.2, 0.6]", "[0, 0, 1.2, 0.6]");
        let outside_stage: Stage = serde_json::from_str(&outside).unwrap();
        assert!(matches!(
            outside_stage.validate(),
            Err(StageError::InvalidSurface { .. })
        ));
    }

    #[test]
    fn evaluates_per_frame_sampled_tracks_animated_rotations_and_overrides() {
        let s = stage(
            r##"{
                "duration_sec": 1, "fps": 10,
                "camera": { "target": [0, 0, 0], "distance": [5, 7, 9], "elevation_deg": 0 },
                "surfaces": [{
                    "name": "card",
                    "size": [4, 2],
                    "position": [[0, 1, 2], 0, 0],
                    "rotation_deg": [0, [0, 90, 0], 0],
                    "color": "#ffffff"
                }]
            }"##,
        );
        let a = Assets {
            images: Vec::new(),
            bindings: Vec::new(),
            shader: None,
            slots: vec![vec![]],
            overlay: Vec::new(),
            dynamic: Vec::new(),
        };
        let f0 = s.frame(0, &a);
        let f1 = s.frame(1, &a);
        assert!((f0.view.focus - 5.0).abs() < 1e-5);
        assert!((f1.view.focus - 7.0).abs() < 1e-5);
        assert!((f1.quads[0].center[0] - 1.0).abs() < 1e-5);
        // Rotated 90 deg around Y maps local +X to -Z
        assert!(f1.quads[0].half_u[0].abs() < 1e-5);
        assert!((f1.quads[0].half_u[2] + 2.0).abs() < 1e-5);

        let ov: FrameOverride = serde_json::from_str(
            r#"{"camera": {"distance": 12.0}, "surfaces": {"card": {"position": [3, 4, 5], "opacity": 0.4}}}"#,
        )
        .unwrap();
        let f_ov = s.frame_with_override(1, &a, Some(&ov));
        assert!((f_ov.view.focus - 12.0).abs() < 1e-5);
        assert_eq!(f_ov.quads[0].center, [3.0, 4.0, 5.0]);
        assert!((f_ov.quads[0].opacity - 0.4).abs() < 1e-5);
    }

    #[test]
    fn validates_shader_pass_and_evaluates_params_and_overrides() {
        let s = stage(
            r#"{
                "duration_sec": 1, "fps": 10,
                "camera": { "target": [0, 0, 0], "distance": 5, "elevation_deg": 0 },
                "shader": {
                    "src": "cloud.wgsl",
                    "params": [0.25, [0.0, 0.5, 1.0]],
                    "compute": { "workgroups": [4, 4, 1], "state_floats": 256, "substeps": 2, "warmup_frames": 4 }
                },
                "surfaces": []
            }"#,
        );
        let a = Assets {
            images: Vec::new(),
            bindings: Vec::new(),
            shader: None,
            slots: Vec::new(),
            overlay: Vec::new(),
            dynamic: Vec::new(),
        };
        let f1 = s.frame(1, &a);
        assert!((f1.dt - 0.1).abs() < 1e-6);
        assert_eq!(f1.shader_params, vec![0.25, 0.5]);

        let ov: FrameOverride = serde_json::from_str(r#"{"shader_params": [0.9, 0.1]}"#).unwrap();
        assert_eq!(
            s.frame_with_override(1, &a, Some(&ov)).shader_params,
            vec![0.9, 0.1]
        );

        let zero_wg: Stage = serde_json::from_str(
            r#"{
                "duration_sec": 1, "fps": 10,
                "camera": { "target": [0, 0, 0], "distance": 5, "elevation_deg": 0 },
                "shader": { "src": "cloud.wgsl", "compute": { "workgroups": [0, 1, 1] } },
                "surfaces": []
            }"#,
        )
        .unwrap();
        assert!(matches!(
            zero_wg.validate(),
            Err(StageError::InvalidShader { .. })
        ));
    }
}
