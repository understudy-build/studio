//! Physical camera framing, depth of field, photo recipes, and shot-list timeline evaluation.

use serde::{Deserialize, Serialize};
use thiserror::Error;
use understudy_build_device::{DeviceId, DeviceSpec};

#[derive(Debug, Error)]
pub enum OpticsError {
    #[error("shot list must contain at least one shot")]
    EmptyShotList,
    #[error("invalid render dimensions {width}x{height} (must be at least 64x64)")]
    InvalidDimensions { width: u32, height: u32 },
    #[error("invalid frame rate {0} (must be between 1 and 240)")]
    InvalidFps(u32),
    #[error("invalid vertical field of view {0} deg (must be between 10 and 120)")]
    InvalidFov(f32),
    #[error("invalid page height {0} pt (must be positive)")]
    InvalidPageHeight(f32),
    #[error("shot {index} ('{name}') has invalid duration {duration}s (must be > 0)")]
    InvalidDuration {
        index: usize,
        name: String,
        duration: f32,
    },
    #[error("shot {index} ('{name}') has invalid aperture f/{f_number} (must be >= 0.7)")]
    InvalidAperture {
        index: usize,
        name: String,
        f_number: f32,
    },
    #[error("shot {index} ('{name}') has invalid distance scale {scale} (must be > 0.05)")]
    InvalidDistScale {
        index: usize,
        name: String,
        scale: f32,
    },
    #[error("frame index {frame} out of range (total frames: {total})")]
    FrameOutOfRange { frame: u32, total: u32 },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum ThemeMode {
    #[default]
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "kebab-case")]
pub enum EasingKind {
    /// Ease in over the first quarter, then hold constant speed through the cut.
    #[default]
    Glide,
    /// Ease out to land cleanly on the closing shot.
    EaseOut,
    /// Smooth S-curve in and out.
    EaseInOut,
    Linear,
}

/// Accepts either a single constant value (`11.0`) or a `[start, end]` pair (`[-22.0, -17.0]`).
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ParamCurve {
    Const(f32),
    Range(f32, f32),
}

impl ParamCurve {
    #[must_use]
    pub fn sample(self, t: f32) -> f32 {
        match self {
            Self::Const(v) => v,
            Self::Range(a, b) => lerp(a, b, t),
        }
    }

    #[must_use]
    pub const fn endpoints(self) -> (f32, f32) {
        match self {
            Self::Const(v) => (v, v),
            Self::Range(a, b) => (a, b),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct HandheldSpec {
    #[serde(default = "default_handheld_enabled")]
    pub enabled: bool,
    #[serde(default = "default_handheld_yaw")]
    pub yaw_deg: f32,
    #[serde(default = "default_handheld_pitch")]
    pub pitch_deg: f32,
    #[serde(default = "default_handheld_roll")]
    pub roll_deg: f32,
    #[serde(default = "default_handheld_dist")]
    pub dist_fraction: f32,
}

const fn default_handheld_enabled() -> bool {
    true
}
const fn default_handheld_yaw() -> f32 {
    0.18
}
const fn default_handheld_pitch() -> f32 {
    0.14
}
const fn default_handheld_roll() -> f32 {
    0.10
}
const fn default_handheld_dist() -> f32 {
    0.003
}

impl Default for HandheldSpec {
    fn default() -> Self {
        Self {
            enabled: true,
            yaw_deg: default_handheld_yaw(),
            pitch_deg: default_handheld_pitch(),
            roll_deg: default_handheld_roll(),
            dist_fraction: default_handheld_dist(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct HandheldOffset {
    pub yaw_deg: f32,
    pub pitch_deg: f32,
    pub roll_deg: f32,
    pub dist_mult: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum PhotoRecipe {
    StraightOn,
    LowCloseup,
    TextMacro,
    EdgeMacro,
    SquareShallow,
    DeskThreeQuarter,
    FullDevice,
}

#[derive(Debug, Clone)]
pub struct PhotoRecipeOptions {
    pub device: DeviceId,
    pub width: u32,
    pub height: u32,
    pub page_height_pt: f32,
    pub domain: Option<String>,
    pub theme: ThemeMode,
    pub include_chrome: bool,
    pub scroll_pt: f32,
}

impl PhotoRecipe {
    /// Builds a single-frame `ShotList` matching the `photographing-software` shot recipes table.
    #[must_use]
    #[expect(
        clippy::too_many_lines,
        reason = "static recipe parameter table mapping each preset to a complete ShotList"
    )]
    pub fn into_shot_list(self, opts: PhotoRecipeOptions) -> ShotList {
        let (yaw, pitch, dist_h, vfov, tilt, f_number, aim_u, aim_v, focus_u, focus_v, clamp) =
            match self {
                Self::StraightOn => (
                    -16.0, None, 1.6, 36.0, 6.0, 2.8, 0.0, 0.04, -0.18, 0.18, false,
                ),
                Self::LowCloseup => (
                    -34.0,
                    Some(-17.0),
                    1.3,
                    40.0,
                    14.0,
                    1.8,
                    0.0,
                    0.14,
                    0.0,
                    0.18,
                    false,
                ),
                Self::TextMacro => (
                    -30.0,
                    Some(-5.0),
                    0.6,
                    38.0,
                    12.0,
                    1.4,
                    -0.22,
                    0.20,
                    -0.22,
                    0.20,
                    false,
                ),
                Self::EdgeMacro => (
                    40.0,
                    Some(-8.0),
                    0.8,
                    42.0,
                    14.0,
                    1.8,
                    0.28,
                    0.10,
                    0.28,
                    0.10,
                    false,
                ),
                Self::SquareShallow => (
                    0.0,
                    Some(-6.0),
                    1.5,
                    34.0,
                    0.0,
                    1.2,
                    -0.15,
                    0.15,
                    -0.22,
                    0.20,
                    false,
                ),
                Self::DeskThreeQuarter => (
                    40.0,
                    Some(22.0),
                    2.2,
                    34.0,
                    20.0,
                    2.8,
                    0.05,
                    -0.26,
                    0.12,
                    -0.05,
                    false,
                ),
                Self::FullDevice => (
                    -12.0,
                    Some(8.0),
                    3.0,
                    42.0,
                    6.0,
                    8.0,
                    0.0,
                    -0.20,
                    0.0,
                    0.05,
                    false,
                ),
            };
        ShotList {
            device: opts.device,
            width: opts.width,
            height: opts.height,
            fps: 30,
            vfov_deg: vfov,
            lid_tilt_deg: Some(tilt),
            page_height_pt: opts.page_height_pt,
            include_chrome: opts.include_chrome,
            domain: opts.domain,
            theme: opts.theme,
            hdri_rot_rad: match self {
                Self::FullDevice => 1.85,
                Self::StraightOn
                | Self::LowCloseup
                | Self::TextMacro
                | Self::EdgeMacro
                | Self::SquareShallow
                | Self::DeskThreeQuarter => 3.65,
            },
            hdri_exposure: 0.65,
            glare: 0.09,
            screen_brightness: 0.94,
            handheld: HandheldSpec {
                enabled: false,
                ..Default::default()
            },
            page_image: None,
            page_fps: None,
            page_loop: false,
            page_start_sec: 0.0,
            hdri_path: None,
            companion: None,
            shots: vec![ShotSpec {
                name: format!("{self:?}"),
                move_label: "Still".to_owned(),
                duration_sec: 1.0,
                aim_u: ParamCurve::Const(aim_u),
                aim_v: ParamCurve::Const(aim_v),
                focus_u: ParamCurve::Const(focus_u),
                focus_v: ParamCurve::Const(focus_v),
                yaw_deg: ParamCurve::Const(yaw),
                pitch_deg: pitch.map(ParamCurve::Const),
                dist_scale: ParamCurve::Const(1.0),
                dist_in_screen_heights: Some(ParamCurve::Const(dist_h)),
                f_number: ParamCurve::Const(f_number),
                scroll_pt: ParamCurve::Const(opts.scroll_pt),
                roll_deg: ParamCurve::Const(0.0),
                easing: EasingKind::Linear,
                rack_window: None,
                align_top: false,
                clamp_to_screen: clamp,
                pointer: None,
                spotlight: None,
            }],
        }
    }
}

/// Animated pointer and optional click ripple rendered directly on the 3D device screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScreenPointerSpec {
    /// Horizontal position in normalized screen UV (`0` left .. `1` right).
    pub u: ParamCurve,
    /// Vertical position in normalized screen UV (`0` top .. `1` bottom).
    pub v: ParamCurve,
    #[serde(default = "default_one_curve")]
    pub opacity: ParamCurve,
    #[serde(default = "default_one_f32")]
    pub scale: f32,
    /// Optional normalized shot progress (`0..1`) when a click ripple triggers.
    #[serde(default)]
    pub click_at: Option<f32>,
    /// Ripple duration in seconds (default `0.45`).
    #[serde(default = "default_ripple_sec")]
    pub ripple_duration_sec: f32,
}

/// Dimming spotlight rendered directly on the 3D device screen.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ScreenSpotlightSpec {
    /// `[u0, v0, u1, v1]` lit region in normalized screen UV (`0..1`).
    pub rect: [f32; 4],
    /// Dimming strength outside the spotlight (`0..1`, default `0.55`).
    #[serde(default = "default_dim_curve")]
    pub dim: ParamCurve,
    /// Corner radius as a fraction of screen height (default `0.025`).
    #[serde(default = "default_spot_radius")]
    pub radius: f32,
}

/// Optional secondary hardware device placed beside the primary device in 3D multi-device framing.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CompanionSpec {
    pub device: DeviceId,
    /// Optional screen image, video, or frame sequence path (relative to `shots.json`).
    #[serde(default)]
    pub page_image: Option<String>,
    /// Optional `[x, y, z]` world-space center offset in metres relative to the primary device;
    /// when omitted, auto-places the companion on the desk beside the primary device.
    #[serde(default)]
    pub offset_m: Option<[f32; 3]>,
    /// Yaw rotation in degrees toward the camera (default `-16`).
    #[serde(default = "default_companion_yaw")]
    pub yaw_deg: f32,
    /// Tilt-back angle in degrees (default `8`).
    #[serde(default = "default_companion_tilt")]
    pub tilt_deg: f32,
}

const fn default_one_curve() -> ParamCurve {
    ParamCurve::Const(1.0)
}
const fn default_one_f32() -> f32 {
    1.0
}
const fn default_ripple_sec() -> f32 {
    0.45
}
const fn default_dim_curve() -> ParamCurve {
    ParamCurve::Const(0.55)
}
const fn default_spot_radius() -> f32 {
    0.025
}
const fn default_companion_yaw() -> f32 {
    -16.0
}
const fn default_companion_tilt() -> f32 {
    8.0
}

/// Evaluated per-frame pointer, click ripple, and spotlight state on the 3D screen.
#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub struct ScreenFxState {
    pub cursor_u: f32,
    pub cursor_v: f32,
    pub cursor_opacity: f32,
    pub cursor_scale: f32,
    pub ripple_u: f32,
    pub ripple_v: f32,
    pub ripple_progress: f32,
    pub spotlight_rect: [f32; 4],
    pub spotlight_dim: f32,
    pub spotlight_radius: f32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShotSpec {
    pub name: String,
    #[serde(default)]
    pub move_label: String,
    pub duration_sec: f32,
    pub aim_u: ParamCurve,
    pub aim_v: ParamCurve,
    pub focus_u: ParamCurve,
    pub focus_v: ParamCurve,
    pub yaw_deg: ParamCurve,
    /// Optional explicit camera elevation in degrees. When omitted, keeps lid verticals parallel.
    #[serde(default)]
    pub pitch_deg: Option<ParamCurve>,
    pub dist_scale: ParamCurve,
    /// Optional physical distance in screen heights (H), overriding `dist_scale` (used by photo recipes).
    #[serde(default)]
    pub dist_in_screen_heights: Option<ParamCurve>,
    #[serde(default = "default_f_number")]
    pub f_number: ParamCurve,
    #[serde(default)]
    pub scroll_pt: ParamCurve,
    #[serde(default)]
    pub roll_deg: ParamCurve,
    #[serde(default)]
    pub easing: EasingKind,
    /// Optional `[start_frac, end_frac]` window (e.g. `[0.20, 0.52]`) for rack focus interpolation.
    #[serde(default)]
    pub rack_window: Option<(f32, f32)>,
    /// Pin the top of the frame to the screen's top edge so OS/browser chrome stays visible.
    #[serde(default)]
    pub align_top: bool,
    /// Clamp aim inside screen bounds so no bezel or room edge enters the frame (default: true).
    #[serde(default = "default_true")]
    pub clamp_to_screen: bool,
    /// Optional 3D screen-space cursor and click ripple.
    #[serde(default)]
    pub pointer: Option<ScreenPointerSpec>,
    /// Optional 3D screen-space spotlight dimming outside a region.
    #[serde(default)]
    pub spotlight: Option<ScreenSpotlightSpec>,
}

const fn default_f_number() -> ParamCurve {
    ParamCurve::Const(2.8)
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ShotList {
    #[serde(default = "default_device")]
    pub device: DeviceId,
    #[serde(default = "default_width")]
    pub width: u32,
    #[serde(default = "default_height")]
    pub height: u32,
    #[serde(default = "default_fps")]
    pub fps: u32,
    #[serde(default = "default_vfov_deg")]
    pub vfov_deg: f32,
    #[serde(default)]
    pub lid_tilt_deg: Option<f32>,
    pub page_height_pt: f32,
    #[serde(default = "default_true")]
    pub include_chrome: bool,
    #[serde(default)]
    pub domain: Option<String>,
    #[serde(default)]
    pub theme: ThemeMode,
    #[serde(default = "default_hdri_rot")]
    pub hdri_rot_rad: f32,
    #[serde(default = "default_hdri_exposure")]
    pub hdri_exposure: f32,
    #[serde(default = "default_glare")]
    pub glare: f32,
    #[serde(default = "default_screen_brightness")]
    pub screen_brightness: f32,
    #[serde(default)]
    pub handheld: HandheldSpec,
    /// Optional asset paths so `studio preview` / `studio render` can resolve directly from the JSON.
    #[serde(default)]
    pub page_image: Option<String>,
    /// Override frame rate when `page_image` (or `--page`) is a video clip or frame sequence.
    #[serde(default)]
    pub page_fps: Option<f32>,
    /// Loop `page_image` (or `--page`) when it is a video clip or frame sequence.
    #[serde(default)]
    pub page_loop: bool,
    /// Start offset into a video clip or frame sequence page texture, in seconds.
    #[serde(default)]
    pub page_start_sec: f32,
    #[serde(default)]
    pub hdri_path: Option<String>,
    /// Optional companion device framed beside the primary device on the same 3D desk.
    #[serde(default)]
    pub companion: Option<CompanionSpec>,
    pub shots: Vec<ShotSpec>,
}

const fn default_device() -> DeviceId {
    DeviceId::MacbookPro14
}
const fn default_width() -> u32 {
    1920
}
const fn default_height() -> u32 {
    1080
}
const fn default_fps() -> u32 {
    30
}
const fn default_vfov_deg() -> f32 {
    36.0
}
const fn default_true() -> bool {
    true
}
const fn default_hdri_rot() -> f32 {
    3.65
}
const fn default_hdri_exposure() -> f32 {
    0.65
}
const fn default_glare() -> f32 {
    0.09
}
const fn default_screen_brightness() -> f32 {
    0.94
}

impl Default for ParamCurve {
    fn default() -> Self {
        Self::Const(0.0)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct ShotSpan {
    pub index: usize,
    pub name: String,
    pub move_label: String,
    pub start_frame: u32,
    pub frame_count: u32,
    pub duration_sec: f32,
    pub scroll_speed_pt_per_sec: f32,
}

#[derive(Debug, Clone, PartialEq)]
pub struct CameraState {
    pub frame_index: u32,
    pub shot_index: usize,
    pub width: u32,
    pub height: u32,
    pub cam_pos: [f32; 3],
    pub cam_right: [f32; 3],
    pub cam_up: [f32; 3],
    pub cam_fwd: [f32; 3],
    pub tan_half_vfov: f32,
    pub focal_len_m: f32,
    pub focus_dist_m: f32,
    pub f_number: f32,
    pub dist_m: f32,
    pub clamped_aim_u: f32,
    pub clamped_aim_v: f32,
    pub scroll_pt: f32,
    pub screen_fx: ScreenFxState,
}

#[derive(Debug, Clone)]
pub struct Timeline {
    spec: ShotList,
    device: DeviceSpec,
    spans: Vec<ShotSpan>,
    cut_frames: Vec<u32>,
    total_frames: u32,
}

#[derive(Debug, Clone, Copy)]
pub struct FillQuery {
    pub screen_w_m: f32,
    pub screen_h_m: f32,
    pub yaw_rad: f32,
    pub vfov_rad: f32,
    pub aspect: f32,
    pub margin: f32,
}

#[derive(Debug, Clone, Copy)]
pub struct CocQuery {
    pub focal_len_m: f32,
    pub f_number: f32,
    pub focus_dist_m: f32,
    pub depth_m: f32,
    pub image_height_px: f32,
}

impl Timeline {
    /// Validates a `ShotList` and precomputes shot spans and planned cut frames.
    ///
    /// # Errors
    ///
    /// Returns [`OpticsError`] if the shot list is empty, render dimensions, FPS, FOV, or page
    /// height are out of range, or any shot has an invalid duration, aperture, or distance scale.
    pub fn build(spec: ShotList) -> Result<Self, OpticsError> {
        if spec.shots.is_empty() {
            return Err(OpticsError::EmptyShotList);
        }
        if spec.width < 64 || spec.height < 64 {
            return Err(OpticsError::InvalidDimensions {
                width: spec.width,
                height: spec.height,
            });
        }
        if spec.fps == 0 || spec.fps > 240 {
            return Err(OpticsError::InvalidFps(spec.fps));
        }
        if !(10.0..=120.0).contains(&spec.vfov_deg) {
            return Err(OpticsError::InvalidFov(spec.vfov_deg));
        }
        if spec.page_height_pt <= 0.0 {
            return Err(OpticsError::InvalidPageHeight(spec.page_height_pt));
        }

        let mut spans = Vec::with_capacity(spec.shots.len());
        let mut cut_frames = Vec::with_capacity(spec.shots.len().saturating_sub(1));
        let mut cursor = 0_u32;

        for (index, shot) in spec.shots.iter().enumerate() {
            if shot.duration_sec <= 0.0 || !shot.duration_sec.is_finite() {
                return Err(OpticsError::InvalidDuration {
                    index,
                    name: shot.name.clone(),
                    duration: shot.duration_sec,
                });
            }
            let (f0, f1) = shot.f_number.endpoints();
            if f0 < 0.7 || f1 < 0.7 {
                return Err(OpticsError::InvalidAperture {
                    index,
                    name: shot.name.clone(),
                    f_number: f0.min(f1),
                });
            }
            let (d0, d1) = shot.dist_scale.endpoints();
            if d0 <= 0.05 || d1 <= 0.05 {
                return Err(OpticsError::InvalidDistScale {
                    index,
                    name: shot.name.clone(),
                    scale: d0.min(d1),
                });
            }
            if index > 0 {
                cut_frames.push(cursor);
            }
            let frame_count = (shot.duration_sec * spec.fps as f32).round().max(1.0) as u32;
            let (s0, s1) = shot.scroll_pt.endpoints();
            let scroll_speed_pt_per_sec = (s1 - s0).abs() / shot.duration_sec;
            spans.push(ShotSpan {
                index,
                name: shot.name.clone(),
                move_label: shot.move_label.clone(),
                start_frame: cursor,
                frame_count,
                duration_sec: frame_count as f32 / spec.fps as f32,
                scroll_speed_pt_per_sec,
            });
            cursor += frame_count;
        }

        let device = spec.device.spec();
        Ok(Self {
            spec,
            device,
            spans,
            cut_frames,
            total_frames: cursor,
        })
    }

    #[must_use]
    pub const fn spec(&self) -> &ShotList {
        &self.spec
    }

    #[must_use]
    pub const fn device(&self) -> DeviceSpec {
        self.device
    }

    #[must_use]
    pub fn spans(&self) -> &[ShotSpan] {
        &self.spans
    }

    #[must_use]
    pub fn cut_frames(&self) -> &[u32] {
        &self.cut_frames
    }

    #[must_use]
    pub const fn total_frames(&self) -> u32 {
        self.total_frames
    }

    #[must_use]
    pub fn duration_sec(&self) -> f32 {
        self.total_frames as f32 / self.spec.fps as f32
    }

    #[must_use]
    pub fn lid_tilt_rad(&self) -> f32 {
        self.spec
            .lid_tilt_deg
            .unwrap_or(self.device.default_tilt_deg)
            .to_radians()
    }

    /// Advisory editorial warnings (e.g. shot shorter than 2.5s or scroll faster than 350 CSS px/s).
    #[must_use]
    pub fn warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        for span in &self.spans {
            if span.duration_sec < 2.5 {
                out.push(format!(
                    "shot {} ('{}') is {:.2}s; filming-software recommends >= 2.5s",
                    span.index + 1,
                    span.name,
                    span.duration_sec
                ));
            }
            if span.scroll_speed_pt_per_sec > 350.0 {
                out.push(format!(
                    "shot {} ('{}') scrolls at {:.0} CSS px/s (reading speed is 150-350 CSS px/s)",
                    span.index + 1,
                    span.name,
                    span.scroll_speed_pt_per_sec
                ));
            }
        }
        out
    }

    /// Evaluates the camera state for `frame_index` at the timeline's configured dimensions.
    ///
    /// # Errors
    ///
    /// Returns [`OpticsError::FrameOutOfRange`] when `frame_index >= self.total_frames()`.
    pub fn frame(&self, frame_index: u32) -> Result<CameraState, OpticsError> {
        self.frame_at_size(frame_index, (self.spec.width, self.spec.height))
    }

    /// Evaluates the camera state for `frame_index` at explicit pixel `dimensions`.
    ///
    /// # Errors
    ///
    /// Returns [`OpticsError::FrameOutOfRange`] when `frame_index >= self.total_frames()`.
    #[expect(
        clippy::too_many_lines,
        reason = "single-pass camera kinematics evaluation across easing, framing clamp, and DoF"
    )]
    pub fn frame_at_size(
        &self,
        frame_index: u32,
        dimensions: (u32, u32),
    ) -> Result<CameraState, OpticsError> {
        if frame_index >= self.total_frames {
            return Err(OpticsError::FrameOutOfRange {
                frame: frame_index,
                total: self.total_frames,
            });
        }
        let span = self
            .spans
            .iter()
            .find(|s| frame_index >= s.start_frame && frame_index < s.start_frame + s.frame_count)
            .ok_or(OpticsError::FrameOutOfRange {
                frame: frame_index,
                total: self.total_frames,
            })?;
        let shot = &self.spec.shots[span.index];
        let local = frame_index - span.start_frame;
        let p = if span.frame_count > 1 {
            local as f32 / (span.frame_count - 1) as f32
        } else {
            0.0
        };
        let e = apply_easing(shot.easing, p);
        let focus_t = match shot.rack_window {
            Some((start, end)) if end > start => {
                let rp = ((p - start) / (end - start)).clamp(0.0, 1.0);
                ease_in_out(rp)
            }
            _ => e,
        };

        let seq_t = frame_index as f32 / self.spec.fps as f32;
        let hh = handheld_offset(seq_t, self.spec.handheld);

        let (width, height) = dimensions;
        let aspect = width as f32 / height as f32;
        let vfov = self.spec.vfov_deg.to_radians();
        let tan_v = (vfov * 0.5).tan();
        let tan_h = tan_v * aspect;
        let tilt = self.lid_tilt_rad();

        let yaw_deg = shot.yaw_deg.sample(e) + hh.yaw_deg;
        let yaw = yaw_deg.to_radians();
        let pitch = shot.pitch_deg.map_or_else(
            || level_pitch(tilt, yaw) + hh.pitch_deg.to_radians(),
            |p_curve| p_curve.sample(e).to_radians() + hh.pitch_deg.to_radians(),
        );
        let screen = self.device.screen_m();

        let dist = shot.dist_in_screen_heights.map_or_else(
            || {
                let base_dist = full_fill_distance(FillQuery {
                    screen_w_m: screen.width,
                    screen_h_m: screen.height,
                    yaw_rad: yaw,
                    vfov_rad: vfov,
                    aspect,
                    margin: 1.045,
                });
                base_dist * shot.dist_scale.sample(e) * hh.dist_mult
            },
            |h_mult| (h_mult.sample(e) * screen.height * hh.dist_mult).max(0.03),
        );

        let (clamped_aim_u, clamped_aim_v) = if shot.clamp_to_screen {
            clamp_aim_inside_screen(
                (shot.aim_u.sample(e), shot.aim_v.sample(e)),
                ClampContext {
                    screen_w_m: screen.width,
                    screen_h_m: screen.height,
                    dist_m: dist,
                    yaw_rad: yaw,
                    tan_v,
                    tan_h,
                    align_top: shot.align_top,
                },
            )
        } else {
            (shot.aim_u.sample(e), shot.aim_v.sample(e))
        };

        let target = self
            .device
            .screen_point_m(clamped_aim_u, clamped_aim_v, tilt);
        let dir_from_target = [
            yaw.sin() * pitch.cos(),
            pitch.sin(),
            yaw.cos() * pitch.cos(),
        ];
        let cam_pos = add3(target, scale3(dir_from_target, dist));

        let fwd = norm3(sub3(target, cam_pos));
        let mut right = norm3(cross3(fwd, [0.0, 1.0, 0.0]));
        let mut up = norm3(cross3(right, fwd));

        let roll = (shot.roll_deg.sample(e) + hh.roll_deg).to_radians();
        if roll.abs() > 1e-6 {
            let (sr, cr) = roll.sin_cos();
            let r2 = add3(scale3(right, cr), scale3(up, sr));
            let u2 = add3(scale3(up, cr), scale3(right, -sr));
            right = r2;
            up = u2;
        }

        let focus_point = self.device.screen_point_m(
            shot.focus_u.sample(focus_t),
            shot.focus_v.sample(focus_t),
            tilt,
        );
        let focus_dist_m = dot3(sub3(focus_point, cam_pos), fwd);
        let focal_len_m = 0.012 / tan_v; // 35mm-equivalent 24mm sensor height

        let screen_fx = evaluate_screen_fx(shot, e, local as f32 / self.spec.fps as f32);

        Ok(CameraState {
            frame_index,
            shot_index: span.index,
            width,
            height,
            cam_pos,
            cam_right: right,
            cam_up: up,
            cam_fwd: fwd,
            tan_half_vfov: tan_v,
            focal_len_m,
            focus_dist_m,
            f_number: shot.f_number.sample(e),
            dist_m: dist,
            clamped_aim_u,
            clamped_aim_v,
            scroll_pt: shot.scroll_pt.sample(e),
            screen_fx,
        })
    }
}

fn evaluate_screen_fx(shot: &ShotSpec, eased: f32, local_t_sec: f32) -> ScreenFxState {
    let mut fx = ScreenFxState::default();
    if let Some(ptr) = &shot.pointer {
        fx.cursor_u = ptr.u.sample(eased);
        fx.cursor_v = ptr.v.sample(eased);
        fx.cursor_opacity = ptr.opacity.sample(eased).clamp(0.0, 1.0);
        fx.cursor_scale = ptr.scale.max(0.2);
        if let Some(click_p) = ptr.click_at {
            let click_t = click_p * shot.duration_sec;
            let dt = local_t_sec - click_t;
            let dur = ptr.ripple_duration_sec.max(1e-3);
            if dt >= 0.0 && dt < dur {
                let click_e = apply_easing(shot.easing, click_p);
                fx.ripple_u = ptr.u.sample(click_e);
                fx.ripple_v = ptr.v.sample(click_e);
                fx.ripple_progress = (dt / dur).clamp(0.001, 1.0);
            }
        }
    }
    if let Some(spot) = &shot.spotlight {
        fx.spotlight_rect = spot.rect;
        fx.spotlight_dim = spot.dim.sample(eased).clamp(0.0, 1.0);
        fx.spotlight_radius = spot.radius.max(0.0);
    }
    fx
}

#[derive(Debug, Clone, Copy)]
struct ClampContext {
    screen_w_m: f32,
    screen_h_m: f32,
    dist_m: f32,
    yaw_rad: f32,
    tan_v: f32,
    tan_h: f32,
    align_top: bool,
}

fn clamp_aim_inside_screen(aim: (f32, f32), ctx: ClampContext) -> (f32, f32) {
    let ay = ctx.yaw_rad.abs();
    let yaw_spread = 1.0 + ay.sin() * ctx.tan_h * 1.15;
    let half_vis_h = ctx.dist_m * ctx.tan_v * yaw_spread * 1.04;
    let denom = (ay.cos() - ctx.tan_h * ay.sin()).max(0.25);
    let half_vis_w = (ctx.dist_m * ctx.tan_h / denom) * 1.04;
    let max_u = (0.5 - half_vis_w / ctx.screen_w_m).max(0.0);
    let max_v = (0.5 - half_vis_h / ctx.screen_h_m).max(0.0);
    let u = aim.0.clamp(-max_u, max_u);
    let v = if ctx.align_top {
        max_v
    } else {
        aim.1.clamp(-max_v, max_v)
    };
    (u, v)
}

/// Solves for the camera distance that fills the entire frame with screen content at `yaw_rad`.
///
/// Uses safety margin `margin` (~1.04-1.06):
/// `d = (w/2) * (cos(|yaw|) / (m * tan(hfov/2)) - sin|yaw|)` capped by `h / (2 * m * tan(vfov/2))`.
#[must_use]
pub fn full_fill_distance(q: FillQuery) -> f32 {
    let tan_v = (q.vfov_rad * 0.5).tan();
    let tan_h = tan_v * q.aspect;
    let ay = q.yaw_rad.abs();
    let d_w = (q.screen_w_m * 0.5) * (ay.cos() / (q.margin * tan_h) - ay.sin());
    let d_h = q.screen_h_m / (2.0 * q.margin * tan_v);
    d_w.min(d_h).max(0.02)
}

/// Keeps a tilted screen's vertical edges parallel (no keystone):
/// `pitch = atan(tan(tilt) * cos(yaw))`.
#[must_use]
pub fn level_pitch(lid_tilt_rad: f32, yaw_rad: f32) -> f32 {
    (lid_tilt_rad.tan() * yaw_rad.cos()).atan()
}

/// 35mm-equivalent Circle of Confusion diameter in pixels.
#[must_use]
pub fn coc_px(q: CocQuery) -> f32 {
    let s1 = q.focus_dist_m.max(q.focal_len_m + 0.015);
    let s2 = q.depth_m.max(0.015);
    let c_sensor = (q.focal_len_m * q.focal_len_m) / (q.f_number * (s1 - q.focal_len_m))
        * (s2 - s1).abs()
        / s2;
    c_sensor * (q.image_height_px / 0.024)
}

/// Ease in over the first quarter, then hold constant speed through the cut (`filming-software`).
#[must_use]
pub fn glide(p: f32) -> f32 {
    let p = p.clamp(0.0, 1.0);
    let q = 0.25;
    let total = 1.0 - q * 0.5;
    if p <= q {
        (0.5 * (p * p) / q) / total
    } else {
        (0.5 * q + (p - q)) / total
    }
}

#[must_use]
pub fn ease_in_out(p: f32) -> f32 {
    let p = p.clamp(0.0, 1.0);
    if p < 0.5 {
        2.0 * p * p
    } else {
        1.0 - (-2.0 * p + 2.0).powi(2) * 0.5
    }
}

#[must_use]
pub fn ease_out_cubic(p: f32) -> f32 {
    let p = p.clamp(0.0, 1.0);
    1.0 - (1.0 - p).powi(3)
}

#[must_use]
pub fn apply_easing(kind: EasingKind, p: f32) -> f32 {
    match kind {
        EasingKind::Glide => glide(p),
        EasingKind::EaseOut => ease_out_cubic(p),
        EasingKind::EaseInOut => ease_in_out(p),
        EasingKind::Linear => p.clamp(0.0, 1.0),
    }
}

#[must_use]
pub fn handheld_offset(seq_t_sec: f32, spec: HandheldSpec) -> HandheldOffset {
    if !spec.enabled {
        return HandheldOffset {
            yaw_deg: 0.0,
            pitch_deg: 0.0,
            roll_deg: 0.0,
            dist_mult: 1.0,
        };
    }
    HandheldOffset {
        yaw_deg: spec.yaw_deg * (seq_t_sec * 2.1 + 0.4).sin()
            + (spec.yaw_deg * 0.44) * (seq_t_sec * 5.3 + 1.7).sin(),
        pitch_deg: spec.pitch_deg * (seq_t_sec * 1.7 + 2.1).sin()
            + (spec.pitch_deg * 0.43) * (seq_t_sec * 4.7 + 0.9).sin(),
        roll_deg: spec.roll_deg * (seq_t_sec * 1.3 + 1.2).sin(),
        dist_mult: 1.0 + spec.dist_fraction * (seq_t_sec * 1.9 + 0.6).sin(),
    }
}

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn add3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale3(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn norm3(a: [f32; 3]) -> [f32; 3] {
    let l = dot3(a, a).sqrt().max(1e-8);
    [a[0] / l, a[1] / l, a[2] / l]
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_shot(name: &str, duration_sec: f32) -> ShotSpec {
        ShotSpec {
            name: name.to_owned(),
            move_label: "Text macro".to_owned(),
            duration_sec,
            aim_u: ParamCurve::Range(-0.34, -0.18),
            aim_v: ParamCurve::Const(0.22),
            focus_u: ParamCurve::Range(-0.34, -0.18),
            focus_v: ParamCurve::Const(0.22),
            yaw_deg: ParamCurve::Range(-22.0, -17.0),
            pitch_deg: None,
            dist_scale: ParamCurve::Const(0.48),
            dist_in_screen_heights: None,
            f_number: ParamCurve::Const(3.2),
            scroll_pt: ParamCurve::Const(0.0),
            roll_deg: ParamCurve::Const(0.0),
            easing: EasingKind::Glide,
            rack_window: None,
            align_top: false,
            clamp_to_screen: true,
            pointer: None,
            spotlight: None,
        }
    }

    fn sample_list(shots: Vec<ShotSpec>) -> ShotList {
        ShotList {
            device: DeviceId::MacbookPro14,
            width: 1920,
            height: 1080,
            fps: 30,
            vfov_deg: 36.0,
            lid_tilt_deg: None,
            page_height_pt: 2578.0,
            include_chrome: true,
            domain: Some("understudy.build".to_owned()),
            theme: ThemeMode::Dark,
            hdri_rot_rad: 3.65,
            hdri_exposure: 0.65,
            glare: 0.09,
            screen_brightness: 0.94,
            handheld: HandheldSpec::default(),
            page_image: None,
            page_fps: None,
            page_loop: false,
            page_start_sec: 0.0,
            hdri_path: None,
            companion: None,
            shots,
        }
    }

    #[test]
    fn glide_keeps_constant_velocity_through_cut() {
        assert_eq!(glide(0.0), 0.0);
        assert!((glide(1.0) - 1.0).abs() < 1e-6);
        let v_mid = glide(0.51) - glide(0.50);
        let v_end = glide(1.00) - glide(0.99);
        assert!((v_mid - v_end).abs() < 1e-5);
    }

    #[test]
    fn coc_is_zero_at_focus_plane_and_grows_away() {
        let focal_len_m = 0.012 / (18.0_f32.to_radians()).tan();
        let at_focus = coc_px(CocQuery {
            focal_len_m,
            f_number: 2.0,
            focus_dist_m: 0.20,
            depth_m: 0.20,
            image_height_px: 1080.0,
        });
        let off_focus = coc_px(CocQuery {
            focal_len_m,
            f_number: 2.0,
            focus_dist_m: 0.20,
            depth_m: 0.24,
            image_height_px: 1080.0,
        });
        assert!(at_focus.abs() < 1e-6);
        assert!(off_focus > 5.0);
    }

    #[test]
    fn timeline_rejects_empty_and_invalid_inputs() {
        assert!(matches!(
            Timeline::build(sample_list(vec![])),
            Err(OpticsError::EmptyShotList)
        ));
        let mut bad = sample_shot("bad", 3.0);
        bad.f_number = ParamCurve::Const(0.2);
        assert!(matches!(
            Timeline::build(sample_list(vec![bad])),
            Err(OpticsError::InvalidAperture { .. })
        ));
    }

    #[test]
    fn clamped_aim_keeps_all_four_frustum_corners_on_screen() {
        let mut wide = sample_shot("wide", 4.0);
        wide.yaw_deg = ParamCurve::Const(15.0);
        wide.dist_scale = ParamCurve::Const(0.98);
        wide.aim_u = ParamCurve::Const(0.45);
        wide.aim_v = ParamCurve::Const(0.45);
        wide.align_top = true;
        let tl = Timeline::build(sample_list(vec![wide])).unwrap();
        let cam = tl.frame(0).unwrap();
        let screen = tl.device().screen_m();
        let tilt = tl.lid_tilt_rad();
        let (st, ct) = tilt.sin_cos();
        let sx = [1.0, 0.0, 0.0];
        let sy = [0.0, ct, -st];
        let sn = [0.0, st, ct];
        let aspect = cam.width as f32 / cam.height as f32;

        for &(nx, ny) in &[(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
            let rd = norm3(add3(
                add3(
                    scale3(cam.cam_right, nx * aspect * cam.tan_half_vfov),
                    scale3(cam.cam_up, ny * cam.tan_half_vfov),
                ),
                cam.cam_fwd,
            ));
            let t = -dot3(cam.cam_pos, sn) / dot3(rd, sn);
            assert!(t > 0.0);
            let hit = add3(cam.cam_pos, scale3(rd, t));
            let lx = dot3(hit, sx).abs();
            let ly = dot3(hit, sy).abs();
            assert!(
                lx <= screen.width * 0.5,
                "corner ({nx},{ny}) leaked X: {lx}"
            );
            assert!(
                ly <= screen.height * 0.5,
                "corner ({nx},{ny}) leaked Y: {ly}"
            );
        }
    }

    #[test]
    fn cut_frames_match_cumulative_shot_durations() {
        let tl = Timeline::build(sample_list(vec![
            sample_shot("s1", 3.5),
            sample_shot("s2", 4.5),
            sample_shot("s3", 3.0),
        ]))
        .unwrap();
        assert_eq!(tl.cut_frames(), &[105, 240]);
        assert_eq!(tl.total_frames(), 330);
    }

    #[test]
    fn photo_recipes_honor_screen_height_distances_and_unclamped_framing() {
        let list = PhotoRecipe::DeskThreeQuarter.into_shot_list(PhotoRecipeOptions {
            device: DeviceId::MacbookPro14,
            width: 1500,
            height: 1000,
            page_height_pt: 2578.0,
            domain: Some("understudy.build".to_owned()),
            theme: ThemeMode::Dark,
            include_chrome: true,
            scroll_pt: 0.0,
        });
        let tl = Timeline::build(list).unwrap();
        let cam = tl.frame(0).unwrap();
        let expected_dist = 2.2 * DeviceId::MacbookPro14.spec().screen_m().height;
        assert!((cam.dist_m - expected_dist).abs() < 1e-4);
        assert!((cam.clamped_aim_v - (-0.26)).abs() < 1e-5);
    }
}
