//! A flat layer drawn over the 3D set in screen space: color fields, images and text that
//! rises in word by word. Positions are in stage pixels at the stage's own size; the renderer
//! scales them with the output.

use std::path::{Path, PathBuf};

use image::RgbaImage;
use serde::Deserialize;

use crate::media::{DynamicMedia, MediaKind, MediaOptions, classify_media_path};
use crate::raster::{BoxError, Raster, ink_box};
use crate::{Color, DynamicImageSlot, StageError, Track};

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Overlay {
    /// A solid field, e.g. a full-frame tint behind text.
    Rect {
        color: Color,
        /// `[x, y, width, height]`.
        rect: [f32; 4],
        #[serde(default = "full")]
        opacity: Track,
    },
    /// A PNG, JPEG or SVG (rasterized at its drawn size), e.g. a logo.
    Image {
        src: PathBuf,
        center: [f32; 2],
        height: f32,
        #[serde(default)]
        rise: Option<Rise>,
        #[serde(default = "full")]
        opacity: Track,
    },
    /// An external transparent RGBA image, frame sequence, or alpha video (e.g. `WebM` VP9+alpha
    /// or `ProRes` 4444 rendered by Chrome/HTML/CSS), composited in sRGB after the film finish.
    Layer {
        src: PathBuf,
        /// `[x, y, width, height]` in stage pixels; defaults to full stage `[0, 0, width, height]`.
        #[serde(default)]
        rect: Option<[f32; 4]>,
        /// Time in seconds when this layer becomes visible and starts playing.
        #[serde(default)]
        from: f32,
        /// Optional end time in seconds; hidden once `t >= until`.
        #[serde(default)]
        until: Option<f32>,
        /// Override frame rate for a sequence (defaults to stage fps) or video clip.
        #[serde(default)]
        fps: Option<f32>,
        /// Loop the clip or sequence after reaching its end instead of holding the last frame.
        #[serde(default, rename = "loop")]
        looping: bool,
        /// Start offset into the clip or sequence, in seconds.
        #[serde(default)]
        start_sec: f32,
        #[serde(default = "full")]
        opacity: Track,
    },
    /// Keyframed or per-frame pointer cursor with optional click ripples and press feedback.
    Cursor(Box<Cursor>),
    /// Standalone expanding click-ripple ring at `[x, y]` in stage pixels.
    Ripple {
        center: [Track; 2],
        at: f32,
        #[serde(default = "default_ripple_duration")]
        duration_sec: f32,
        #[serde(default = "default_ripple_radius")]
        radius: f32,
        #[serde(default = "default_ripple_width")]
        width: f32,
        #[serde(default = "default_accent")]
        color: Color,
        #[serde(default = "full")]
        opacity: Track,
    },
    /// Full-frame dimming with an animated rounded-rectangle spotlight cutout.
    Spotlight(Box<Spotlight>),
    Text(Box<Text>),
}

const fn full() -> Track {
    Track::Const(1.0)
}
const fn default_cursor_size() -> f32 {
    28.0
}
const fn default_cursor_fill() -> Color {
    Color([0x11, 0x11, 0x11])
}
const fn default_cursor_outline() -> Color {
    Color([0xff, 0xff, 0xff])
}
const fn default_accent() -> Color {
    Color([0xff, 0x5a, 0x36])
}
const fn default_black() -> Color {
    Color([0x00, 0x00, 0x00])
}
const fn default_ripple_duration() -> f32 {
    0.45
}
const fn default_ripple_radius() -> f32 {
    42.0
}
const fn default_ripple_width() -> f32 {
    3.0
}
const fn default_spotlight_radius() -> Track {
    Track::Const(14.0)
}
const fn default_spotlight_dim() -> Track {
    Track::Const(0.55)
}
const fn default_spotlight_feather() -> Track {
    Track::Const(8.0)
}

/// Visual style for [`Overlay::Cursor`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum CursorStyle {
    #[default]
    Arrow,
    Pointer,
    Dot,
}

/// A click event emitted by [`Cursor`]: briefly dips cursor scale and expands a ripple ring.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Click {
    pub at: f32,
    /// Surface expected under the hotspot. Used for review, never for positioning.
    #[serde(default)]
    pub target: Option<String>,
    #[serde(default = "default_ripple_duration")]
    pub duration_sec: f32,
    #[serde(default = "default_ripple_radius")]
    pub radius: f32,
    #[serde(default = "default_ripple_width")]
    pub width: f32,
    #[serde(default = "default_accent")]
    pub color: Color,
}

/// Keyframed or per-frame pointer overlay with optional click-ripple events.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Cursor {
    pub x: Track,
    pub y: Track,
    /// Base height in stage pixels (default `28`).
    #[serde(default = "default_cursor_size")]
    pub size: f32,
    #[serde(default = "full")]
    pub scale: Track,
    #[serde(default)]
    pub style: CursorStyle,
    #[serde(default = "default_cursor_fill")]
    pub color: Color,
    #[serde(default = "default_cursor_outline")]
    pub outline: Color,
    #[serde(default)]
    pub clicks: Vec<Click>,
    #[serde(default = "full")]
    pub opacity: Track,
}

/// Full-frame dimming layer with a softly feathered rounded-rectangle spotlight cutout.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Spotlight {
    /// `[x, y, width, height]` of the lit region in stage pixels.
    pub rect: [Track; 4],
    /// Cutout corner radius in stage pixels.
    #[serde(default = "default_spotlight_radius")]
    pub radius: Track,
    /// Background dimming opacity (`0..1`).
    #[serde(default = "default_spotlight_dim")]
    pub dim: Track,
    /// Edge softness in stage pixels.
    #[serde(default = "default_spotlight_feather")]
    pub feather: Track,
    #[serde(default = "default_black")]
    pub color: Color,
    #[serde(default = "full")]
    pub opacity: Track,
}

/// Fades in while sliding up by `offset` pixels and sharpening from `blur` pixels, easing out.
#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Rise {
    pub at: f32,
    #[serde(default = "default_rise")]
    pub duration: f32,
    #[serde(default)]
    pub offset: f32,
    #[serde(default)]
    pub blur: f32,
}

const fn default_rise() -> f32 {
    0.55
}

impl Rise {
    /// Progress at `t`, from 0 (hidden) to 1 (settled).
    #[must_use]
    pub fn progress(&self, t: f32) -> f32 {
        ease_out_cubic((t - self.at) / self.duration.max(1e-3))
    }
}

fn ease_out_cubic(x: f32) -> f32 {
    1.0 - (1.0 - x.clamp(0.0, 1.0)).powi(3)
}

/// One line of text, centered on `center`, whose words rise in one after another.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Text {
    pub text: String,
    pub center: [f32; 2],
    pub font: Font,
    #[serde(default)]
    pub uppercase: bool,
    /// When the first word starts to rise, and how.
    pub rise: Rise,
    /// Seconds between consecutive words.
    #[serde(default)]
    pub stagger: f32,
    #[serde(default)]
    pub order: WordOrder,
    /// A dot before the line, rising with the first word.
    #[serde(default)]
    pub marker: Option<Marker>,
    /// A rule under the line that draws across while the words rise.
    #[serde(default)]
    pub underline: Option<Underline>,
    #[serde(default = "full")]
    pub opacity: Track,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Font {
    pub family: String,
    pub size: f32,
    #[serde(default = "default_weight")]
    pub weight: u16,
    #[serde(default)]
    pub letter_spacing: f32,
    pub color: Color,
}

const fn default_weight() -> u16 {
    400
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WordOrder {
    #[default]
    LeftToRight,
    RightToLeft,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Marker {
    pub color: Color,
    pub radius: f32,
    /// Space between the dot and the first letter.
    pub gap: f32,
}

#[derive(Debug, Clone, Copy, PartialEq, Deserialize)]
pub struct Underline {
    pub color: Color,
    pub thickness: f32,
    /// Distance from the line's center down to the rule.
    pub offset: f32,
    #[serde(default)]
    pub from: Side,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Side {
    #[default]
    Left,
    Right,
}

/// What the renderer draws for one overlay element in one frame.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sprite {
    pub paint: SpritePaint,
    /// `[x0, y0, x1, y1]` in output pixels.
    pub rect: [f32; 4],
    pub opacity: f32,
    pub blur_px: f32,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SpritePaint {
    /// Linear RGB.
    Color([f32; 3]),
    /// Index into the prepared images.
    Image(usize),
    /// Expanding ring centered in `Sprite::rect` (`radius_px` and `width_px` in output pixels).
    Ripple {
        color: [f32; 3],
        radius_px: f32,
        width_px: f32,
    },
    /// Full-frame dimming with a rounded-rectangle cutout (`hole` = `[x0, y0, x1, y1]` output px).
    Spotlight {
        color: [f32; 3],
        hole: [f32; 4],
        radius_px: f32,
        feather_px: f32,
    },
}

/// An overlay element with its pixels rasterized and its layout measured.
#[derive(Debug, Clone)]
pub(crate) enum Prepared {
    Rect {
        color: [f32; 3],
        rect: [f32; 4],
        opacity: Track,
    },
    Image {
        image: usize,
        rect: [f32; 4],
        rise: Option<Rise>,
        opacity: Track,
    },
    Layer {
        image: usize,
        rect: [f32; 4],
        from: f32,
        until: Option<f32>,
        opacity: Track,
    },
    Cursor {
        image: usize,
        size: [f32; 2],
        hotspot: [f32; 2],
        x: Track,
        y: Track,
        scale: Track,
        clicks: Vec<Click>,
        opacity: Track,
    },
    Ripple {
        center: [Track; 2],
        at: f32,
        duration_sec: f32,
        radius: f32,
        width: f32,
        color: [f32; 3],
        opacity: Track,
    },
    Spotlight {
        stage_size: [f32; 2],
        rect: [Track; 4],
        radius: Track,
        dim: Track,
        feather: Track,
        color: [f32; 3],
        opacity: Track,
    },
    Text {
        /// Each word's image (the whole line box, only that word visible) and start time.
        words: Vec<(usize, f32)>,
        ink: Option<[f32; 4]>,
        rect: [f32; 4],
        rise: Rise,
        opacity: Track,
        marker: Option<(usize, [f32; 4])>,
        underline: Option<PreparedUnderline>,
    },
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct PreparedUnderline {
    color: [f32; 3],
    span: [f32; 2],
    y: f32,
    thickness: f32,
    from: Side,
    start: f32,
    end: f32,
}

pub(crate) struct Prepare<'a> {
    pub raster: &'a Raster,
    pub base: &'a Path,
    /// Output pixels per stage pixel.
    pub scale: f32,
    /// Stage width in stage pixels.
    pub width: f32,
    /// Stage height in stage pixels.
    pub height: f32,
    /// Stage frame rate.
    pub fps: f32,
}

impl Overlay {
    pub(crate) fn validate(&self, index: usize) -> Result<(), StageError> {
        if let Self::Cursor(cursor) = self
            && cursor.clicks.iter().any(|click| {
                click
                    .target
                    .as_deref()
                    .is_some_and(|target| target.trim().is_empty())
            })
        {
            return Err(StageError::InvalidOverlay {
                index,
                problem: "click target must name a surface".into(),
            });
        }
        if let Self::Text(text) = self
            && text.text.split_whitespace().next().is_none()
        {
            return Err(StageError::InvalidOverlay {
                index,
                problem: "text has no words".into(),
            });
        }
        Ok(())
    }

    #[expect(
        clippy::too_many_lines,
        reason = "dispatches preparation for each of the seven Overlay variants"
    )]
    pub(crate) fn prepare(
        &self,
        p: &Prepare<'_>,
        images: &mut Vec<RgbaImage>,
        dynamic: &mut Vec<DynamicImageSlot>,
    ) -> Result<Prepared, BoxError> {
        Ok(match self {
            Self::Rect {
                color,
                rect,
                opacity,
            } => Prepared::Rect {
                color: color.linear(),
                rect: [rect[0], rect[1], rect[0] + rect[2], rect[1] + rect[3]],
                opacity: opacity.clone(),
            },
            Self::Image {
                src,
                center,
                height,
                rise,
                opacity,
            } => {
                let path = p.base.join(src);
                let natural = p.raster.file(&path, 1.0)?;
                let width = height * natural.width() as f32 / natural.height().max(1) as f32;
                let img = if path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("svg"))
                {
                    p.raster
                        .file(&path, height * p.scale / natural.height().max(1) as f32)?
                } else {
                    natural
                };
                images.push(img);
                Prepared::Image {
                    image: images.len() - 1,
                    rect: [
                        center[0] - width / 2.0,
                        center[1] - height / 2.0,
                        center[0] + width / 2.0,
                        center[1] + height / 2.0,
                    ],
                    rise: *rise,
                    opacity: opacity.clone(),
                }
            }
            Self::Layer {
                src,
                rect,
                from,
                until,
                fps,
                looping,
                start_sec,
                opacity,
            } => {
                let path = p.base.join(src);
                let img = match classify_media_path(&path) {
                    MediaKind::Static => p.raster.file(&path, 1.0)?,
                    MediaKind::Video | MediaKind::Sequence => {
                        let media = DynamicMedia::open(
                            &path,
                            MediaOptions {
                                fps: *fps,
                                looping: *looping,
                                start_sec: *start_sec,
                            },
                            p.fps,
                        )?;
                        let first = media.frame_at(0.0)?;
                        let image_index = images.len();
                        dynamic.push(DynamicImageSlot {
                            image_index,
                            from_sec: *from,
                            media,
                        });
                        first
                    }
                };
                let image = images.len();
                images.push(img);
                let r = rect.unwrap_or([0.0, 0.0, p.width, p.height]);
                Prepared::Layer {
                    image,
                    rect: [r[0], r[1], r[0] + r[2], r[1] + r[3]],
                    from: *from,
                    until: *until,
                    opacity: opacity.clone(),
                }
            }
            Self::Cursor(cursor) => prepare_cursor(cursor, p, images)?,
            Self::Ripple {
                center,
                at,
                duration_sec,
                radius,
                width,
                color,
                opacity,
            } => Prepared::Ripple {
                center: center.clone(),
                at: *at,
                duration_sec: duration_sec.max(1e-3),
                radius: radius.max(1.0),
                width: width.max(0.5),
                color: color.linear(),
                opacity: opacity.clone(),
            },
            Self::Spotlight(spot) => Prepared::Spotlight {
                stage_size: [p.width, p.height],
                rect: spot.rect.clone(),
                radius: spot.radius.clone(),
                dim: spot.dim.clone(),
                feather: spot.feather.clone(),
                color: spot.color.linear(),
                opacity: spot.opacity.clone(),
            },
            Self::Text(text) => text.prepare(p, images)?,
        })
    }

    pub(crate) const fn opacity(&self) -> &Track {
        match self {
            Self::Rect { opacity, .. }
            | Self::Image { opacity, .. }
            | Self::Layer { opacity, .. }
            | Self::Ripple { opacity, .. } => opacity,
            Self::Cursor(cursor) => &cursor.opacity,
            Self::Spotlight(spot) => &spot.opacity,
            Self::Text(text) => &text.opacity,
        }
    }

    /// Appends every animated track on this overlay (including `opacity`) for validation.
    pub(crate) fn collect_tracks<'a>(&'a self, index: usize, out: &mut Vec<(String, &'a Track)>) {
        out.push((format!("overlay[{index}].opacity"), self.opacity()));
        match self {
            Self::Rect { .. } | Self::Image { .. } | Self::Layer { .. } | Self::Text(_) => {}
            Self::Cursor(c) => {
                out.push((format!("overlay[{index}].x"), &c.x));
                out.push((format!("overlay[{index}].y"), &c.y));
                out.push((format!("overlay[{index}].scale"), &c.scale));
            }
            Self::Ripple { center, .. } => {
                out.push((format!("overlay[{index}].center[0]"), &center[0]));
                out.push((format!("overlay[{index}].center[1]"), &center[1]));
            }
            Self::Spotlight(s) => {
                for (a, tr) in s.rect.iter().enumerate() {
                    out.push((format!("overlay[{index}].rect[{a}]"), tr));
                }
                out.push((format!("overlay[{index}].radius"), &s.radius));
                out.push((format!("overlay[{index}].dim"), &s.dim));
                out.push((format!("overlay[{index}].feather"), &s.feather));
            }
        }
    }
}

impl Text {
    #[expect(
        clippy::too_many_lines,
        reason = "sequential per-word SVG rasterization, ink measurement, marker, and underline layout"
    )]
    fn prepare(&self, p: &Prepare<'_>, images: &mut Vec<RgbaImage>) -> Result<Prepared, BoxError> {
        let text = if self.uppercase {
            self.text.to_uppercase()
        } else {
            self.text.clone()
        };
        let words: Vec<&str> = text.split_whitespace().collect();
        let n = words.len();
        let box_h = (self.font.size * 2.0).ceil();
        let [cx, cy] = self.center;
        let shift = self
            .marker
            .map_or(0.0, |m| f32::midpoint(2.0 * m.radius, m.gap));
        let rect = [0.0, cy - box_h / 2.0, p.width, cy + box_h / 2.0];
        let (px_w, px_h) = (
            (p.width * p.scale).round() as u32,
            (box_h * p.scale).round() as u32,
        );

        // Lay the whole line out once per word, hiding the others, so every word lands exactly
        // where the full line puts it (kerning, shaping and spacing included).
        let mut word_images = Vec::with_capacity(n);
        let mut ink: Option<[u32; 4]> = None;
        for shown in 0..n {
            let spans: Vec<String> = words
                .iter()
                .enumerate()
                .map(|(i, w)| {
                    let visibility = if i == shown { "visible" } else { "hidden" };
                    format!(r#"<tspan visibility="{visibility}">{}</tspan>"#, escape(w))
                })
                .collect();
            let svg = format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" width="{w}" height="{h}" viewBox="0 0 {w} {h}"><text x="{x}" y="{y}" text-anchor="middle" dominant-baseline="central" font-family="{family}" font-size="{size}" font-weight="{weight}" letter-spacing="{spacing}" fill="{fill}">{spans}</text></svg>"#,
                w = p.width,
                h = box_h,
                x = cx + shift,
                y = box_h / 2.0,
                family = escape(&self.font.family),
                size = self.font.size,
                weight = self.font.weight,
                spacing = self.font.letter_spacing,
                fill = self.font.color.hex(),
                spans = spans.join(" "),
            );
            let img = p.raster.svg(&svg, Some(p.base), px_w, px_h)?;
            if let Some(b) = ink_box(&img) {
                ink = Some(ink.map_or(b, |a| {
                    [
                        a[0].min(b[0]),
                        a[1].min(b[1]),
                        a[2].max(b[2]),
                        a[3].max(b[3]),
                    ]
                }));
            }
            images.push(img);
            let start = match self.order {
                WordOrder::LeftToRight => self.rise.at + shown as f32 * self.stagger,
                WordOrder::RightToLeft => self.rise.at + (n - 1 - shown) as f32 * self.stagger,
            };
            word_images.push((images.len() - 1, start));
        }
        let ink_x = ink.map_or([cx, cx], |b| [b[0] as f32 / p.scale, b[2] as f32 / p.scale]);
        let first = word_images
            .iter()
            .map(|w| w.1)
            .fold(f32::INFINITY, f32::min);
        let last = word_images
            .iter()
            .map(|w| w.1)
            .fold(f32::NEG_INFINITY, f32::max);

        let marker = match self.marker {
            Some(m) => {
                let d = 2.0 * m.radius;
                let svg = format!(
                    r#"<svg xmlns="http://www.w3.org/2000/svg" width="{d}" height="{d}"><circle cx="{r}" cy="{r}" r="{r}" fill="{fill}"/></svg>"#,
                    r = m.radius,
                    fill = m.color.hex(),
                );
                let side = (d * p.scale).ceil() as u32;
                images.push(p.raster.svg(&svg, None, side, side)?);
                let mx = ink_x[0] - m.gap - m.radius;
                Some((
                    images.len() - 1,
                    [mx - m.radius, cy - m.radius, mx + m.radius, cy + m.radius],
                ))
            }
            None => None,
        };
        let underline = self.underline.map(|u| PreparedUnderline {
            color: u.color.linear(),
            span: ink_x,
            y: cy + u.offset,
            thickness: u.thickness,
            from: u.from,
            start: first,
            end: last + self.rise.duration,
        });

        Ok(Prepared::Text {
            words: word_images,
            ink: ink.map(|[x, y, right, bottom]| {
                let dy = rect[1] * p.scale;
                [x as f32, y as f32 + dy, right as f32, bottom as f32 + dy]
            }),
            rect,
            rise: self.rise,
            opacity: self.opacity.clone(),
            marker,
            underline,
        })
    }
}

impl Prepared {
    /// Appends this element's sprites at frame `index` (`fps`), scaling stage pixels by `scale`.
    #[expect(
        clippy::too_many_lines,
        reason = "dispatches per-frame sprite emission for each Prepared overlay variant"
    )]
    pub(crate) fn sprites(&self, index: u32, fps: u32, scale: f32, out: &mut Vec<Sprite>) {
        let t = index as f32 / fps.max(1) as f32;
        let px = |r: [f32; 4], dy: f32| {
            [
                r[0] * scale,
                (r[1] + dy) * scale,
                r[2] * scale,
                (r[3] + dy) * scale,
            ]
        };
        let mut push = |paint, rect, opacity: f32, blur_px| {
            if opacity > 0.0 {
                out.push(Sprite {
                    paint,
                    rect,
                    opacity: opacity.min(1.0),
                    blur_px,
                });
            }
        };
        match self {
            Self::Rect {
                color,
                rect,
                opacity,
            } => {
                push(
                    SpritePaint::Color(*color),
                    px(*rect, 0.0),
                    opacity.at_frame(index, fps),
                    0.0,
                );
            }
            Self::Image {
                image,
                rect,
                rise,
                opacity,
            } => {
                let (k, dy, blur) = rise.map_or((1.0, 0.0, 0.0), |r| rising(&r, t));
                push(
                    SpritePaint::Image(*image),
                    px(*rect, dy),
                    k * opacity.at_frame(index, fps),
                    blur * scale,
                );
            }
            Self::Layer {
                image,
                rect,
                from,
                until,
                opacity,
            } => {
                if t >= *from && until.is_none_or(|end| t < end) {
                    push(
                        SpritePaint::Image(*image),
                        px(*rect, 0.0),
                        opacity.at_frame(index, fps),
                        0.0,
                    );
                }
            }
            Self::Cursor {
                image,
                size,
                hotspot,
                x,
                y,
                scale: cscale,
                clicks,
                opacity,
            } => {
                let o = opacity.at_frame(index, fps);
                if o <= 0.0 {
                    return;
                }
                push_cursor_sprites(
                    *image, *size, *hotspot, x, y, cscale, clicks, o, index, fps, t, scale, out,
                );
            }
            Self::Ripple {
                center,
                at,
                duration_sec,
                radius,
                width,
                color,
                opacity,
            } => {
                let dt = t - *at;
                if dt >= 0.0 && dt < *duration_sec {
                    let o = opacity.at_frame(index, fps);
                    let c = [
                        center[0].at_frame(index, fps),
                        center[1].at_frame(index, fps),
                    ];
                    push_ripple_sprite(
                        c,
                        dt / *duration_sec,
                        *radius,
                        *width,
                        *color,
                        o,
                        scale,
                        out,
                    );
                }
            }
            Self::Spotlight {
                stage_size,
                rect,
                radius,
                dim,
                feather,
                color,
                opacity,
            } => {
                let o = (opacity.at_frame(index, fps) * dim.at_frame(index, fps)).clamp(0.0, 1.0);
                if o > 0.0 {
                    let rx = rect[0].at_frame(index, fps);
                    let ry = rect[1].at_frame(index, fps);
                    let rw = rect[2].at_frame(index, fps).max(1.0);
                    let rh = rect[3].at_frame(index, fps).max(1.0);
                    push(
                        SpritePaint::Spotlight {
                            color: *color,
                            hole: px([rx, ry, rx + rw, ry + rh], 0.0),
                            radius_px: radius.at_frame(index, fps).max(0.0) * scale,
                            feather_px: feather.at_frame(index, fps).max(0.0) * scale,
                        },
                        px([0.0, 0.0, stage_size[0], stage_size[1]], 0.0),
                        o,
                        0.0,
                    );
                }
            }
            Self::Text {
                words,
                rect,
                rise,
                opacity,
                marker,
                underline,
                ..
            } => {
                let o = opacity.at_frame(index, fps);
                push_text_sprites(words, *rect, *rise, o, *marker, *underline, t, scale, out);
            }
        }
    }

    pub(crate) fn max_sprites(&self) -> usize {
        match self {
            Self::Rect { .. }
            | Self::Image { .. }
            | Self::Layer { .. }
            | Self::Ripple { .. }
            | Self::Spotlight { .. } => 1,
            Self::Cursor { clicks, .. } => 1 + clicks.len(),
            Self::Text {
                words,
                marker,
                underline,
                ..
            } => words.len() + usize::from(marker.is_some()) + usize::from(underline.is_some()),
        }
    }
}

fn prepare_cursor(
    cursor: &Cursor,
    p: &Prepare<'_>,
    images: &mut Vec<RgbaImage>,
) -> Result<Prepared, BoxError> {
    let h = cursor.size.max(6.0);
    let fill = cursor.color.hex();
    let stroke = cursor.outline.hex();
    let (aspect, hotspot, svg) = match cursor.style {
        CursorStyle::Arrow => (
            0.78_f32,
            [0.08, 0.05],
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 28 36" width="28" height="36"><path d="M3 2 L3 30 L9.8 23.4 L14.5 33.4 L19.2 31.2 L14.6 21.4 L24.5 21.4 Z" fill="{fill}" stroke="{stroke}" stroke-width="2.4" stroke-linejoin="round"/></svg>"#
            ),
        ),
        CursorStyle::Pointer => (
            0.86_f32,
            [0.34, 0.06],
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 36" width="32" height="36"><path d="M11 3 C11 1.6 14 1.6 14 3 L14 15 L17 13.5 C18.5 13.2 20 14 20.5 15.5 L23 14.8 C24.5 14.8 26 15.8 26.2 17.4 L28 17.5 C29.5 17.8 30 19.2 30 21 L28.5 28.5 C27.8 32 24.8 34 21 34 L14 34 C10.5 34 8.2 31.8 6.8 28.6 L2.6 20.2 C1.8 18.5 3.6 16.8 5.4 17.8 L11 21 Z" fill="{fill}" stroke="{stroke}" stroke-width="2.1" stroke-linejoin="round"/></svg>"#
            ),
        ),
        CursorStyle::Dot => (
            1.0_f32,
            [0.5, 0.5],
            format!(
                r#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 32 32" width="32" height="32"><circle cx="16" cy="16" r="11" fill="{fill}" fill-opacity="0.88" stroke="{stroke}" stroke-width="2.6"/></svg>"#
            ),
        ),
    };
    let w = h * aspect;
    let px_w = (w * p.scale * 2.0).ceil().max(8.0) as u32;
    let px_h = (h * p.scale * 2.0).ceil().max(8.0) as u32;
    let img = p.raster.svg(&svg, None, px_w, px_h)?;
    let image = images.len();
    images.push(img);
    Ok(Prepared::Cursor {
        image,
        size: [w, h],
        hotspot,
        x: cursor.x.clone(),
        y: cursor.y.clone(),
        scale: cursor.scale.clone(),
        clicks: cursor.clicks.clone(),
        opacity: cursor.opacity.clone(),
    })
}

#[expect(
    clippy::too_many_arguments,
    reason = "emits active click ripples and the cursor sprite with press scale feedback"
)]
fn push_cursor_sprites(
    image: usize,
    size: [f32; 2],
    hotspot: [f32; 2],
    x_track: &Track,
    y_track: &Track,
    cscale: &Track,
    clicks: &[Click],
    opacity: f32,
    index: u32,
    fps: u32,
    time: f32,
    scale: f32,
    out: &mut Vec<Sprite>,
) {
    let cx = x_track.at_frame(index, fps);
    let cy = y_track.at_frame(index, fps);
    let mut press_scale = 1.0_f32;
    for click in clicks {
        let dt = time - click.at;
        let dur = click.duration_sec.max(1e-3);
        if dt >= 0.0 && dt < dur {
            let click_frame = (click.at * fps as f32).round().max(0.0) as u32;
            let rx = x_track.at_frame(click_frame, fps);
            let ry = y_track.at_frame(click_frame, fps);
            push_ripple_sprite(
                [rx, ry],
                dt / dur,
                click.radius,
                click.width,
                click.color.linear(),
                opacity,
                scale,
                out,
            );
            if dt < 0.16 {
                let dip = (dt / 0.16 * std::f32::consts::PI).sin();
                press_scale = press_scale.min(1.0 - 0.14 * dip);
            }
        }
    }
    let factor = cscale.at_frame(index, fps).max(0.05) * press_scale;
    let width = size[0] * factor;
    let height = size[1] * factor;
    let x0 = cx - hotspot[0] * width;
    let y0 = cy - hotspot[1] * height;
    out.push(Sprite {
        paint: SpritePaint::Image(image),
        rect: [
            x0 * scale,
            y0 * scale,
            (x0 + width) * scale,
            (y0 + height) * scale,
        ],
        opacity: opacity.min(1.0),
        blur_px: 0.0,
    });
}

#[expect(
    clippy::too_many_arguments,
    reason = "computes expanding ring geometry and alpha fade for a click ripple sprite"
)]
fn push_ripple_sprite(
    center: [f32; 2],
    progress: f32,
    max_radius: f32,
    width: f32,
    color: [f32; 3],
    base_opacity: f32,
    scale: f32,
    out: &mut Vec<Sprite>,
) {
    let k = ease_out_cubic(progress);
    let alpha = ((1.0 - progress.clamp(0.0, 1.0)).powf(1.4) * base_opacity).clamp(0.0, 1.0);
    if alpha <= 0.002 {
        return;
    }
    let radius = (max_radius * (0.18 + 0.82 * k)).max(1.0);
    let pad = radius + width + 4.0;
    out.push(Sprite {
        paint: SpritePaint::Ripple {
            color,
            radius_px: radius * scale,
            width_px: (width * (1.0 - 0.35 * progress)).max(0.8) * scale,
        },
        rect: [
            (center[0] - pad) * scale,
            (center[1] - pad) * scale,
            (center[0] + pad) * scale,
            (center[1] + pad) * scale,
        ],
        opacity: alpha,
        blur_px: 0.0,
    });
}

#[expect(
    clippy::too_many_arguments,
    reason = "emits per-word, marker, and underline sprites for a prepared Text overlay"
)]
fn push_text_sprites(
    words: &[(usize, f32)],
    rect: [f32; 4],
    rise: Rise,
    o: f32,
    marker: Option<(usize, [f32; 4])>,
    underline: Option<PreparedUnderline>,
    t: f32,
    scale: f32,
    out: &mut Vec<Sprite>,
) {
    let px = |r: [f32; 4], dy: f32| {
        [
            r[0] * scale,
            (r[1] + dy) * scale,
            r[2] * scale,
            (r[3] + dy) * scale,
        ]
    };
    let mut push = |paint, r, opacity: f32, blur_px| {
        if opacity > 0.0 {
            out.push(Sprite {
                paint,
                rect: r,
                opacity: opacity.min(1.0),
                blur_px,
            });
        }
    };
    for &(image, start) in words {
        let (k, dy, blur) = rising(&Rise { at: start, ..rise }, t);
        push(SpritePaint::Image(image), px(rect, dy), k * o, blur * scale);
    }
    if let Some((image, mrect)) = marker {
        let first = words.iter().map(|w| w.1).fold(f32::INFINITY, f32::min);
        let (k, dy, _) = rising(&Rise { at: first, ..rise }, t);
        push(SpritePaint::Image(image), px(mrect, dy), k * o, 0.0);
    }
    if let Some(u) = underline {
        let k = ease_out_cubic((t - u.start) / (u.end - u.start).max(1e-3));
        let len = (u.span[1] - u.span[0]) * k;
        let (x0, x1) = match u.from {
            Side::Left => (u.span[0], u.span[0] + len),
            Side::Right => (u.span[1] - len, u.span[1]),
        };
        if len > 0.0 {
            push(
                SpritePaint::Color(u.color),
                px([x0, u.y, x1, u.y + u.thickness], 0.0),
                o,
                0.0,
            );
        }
    }
}

/// Opacity factor, vertical offset and blur of a rising element at `t`.
fn rising(rise: &Rise, t: f32) -> (f32, f32, f32) {
    let k = rise.progress(t);
    (k, (1.0 - k) * rise.offset, (1.0 - k) * rise.blur)
}

fn escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rise_eases_out_from_offset_and_blur() {
        let rise = Rise {
            at: 1.0,
            duration: 0.5,
            offset: 20.0,
            blur: 6.0,
        };
        assert_eq!(rising(&rise, 0.9), (0.0, 20.0, 6.0));
        let (k, dy, blur) = rising(&rise, 1.25);
        assert!(k > 0.5, "eases out: past halfway at half time ({k})");
        assert!((dy - (1.0 - k) * 20.0).abs() < 1e-5 && (blur - (1.0 - k) * 6.0).abs() < 1e-5);
        assert_eq!(rising(&rise, 2.0), (1.0, 0.0, 0.0));
    }

    #[test]
    fn underline_draws_from_the_chosen_side() {
        let line = |from| Prepared::Text {
            ink: None,
            words: vec![],
            rect: [0.0, 0.0, 100.0, 10.0],
            rise: Rise {
                at: 0.0,
                duration: 1.0,
                offset: 0.0,
                blur: 0.0,
            },
            opacity: Track::Const(1.0),
            marker: None,
            underline: Some(PreparedUnderline {
                color: [1.0, 0.0, 0.0],
                span: [10.0, 90.0],
                y: 50.0,
                thickness: 4.0,
                from,
                start: 0.0,
                end: 1.0,
            }),
        };
        let mut sprites = Vec::new();
        line(Side::Right).sprites(5, 10, 2.0, &mut sprites);
        let [x0, y0, x1, y1] = sprites[0].rect;
        assert_eq!(
            (x1, y0, y1),
            (180.0, 100.0, 108.0),
            "anchored on the right, scaled by 2"
        );
        assert!(x0 > 20.0 && x0 < 180.0);
        sprites.clear();
        line(Side::Left).sprites(5, 10, 2.0, &mut sprites);
        assert_eq!(sprites[0].rect[0], 20.0, "anchored on the left");
    }
}
