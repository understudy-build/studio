//! A flat layer drawn over the 3D set in screen space: color fields, images and text that
//! rises in word by word. Positions are in stage pixels at the stage's own size; the renderer
//! scales them with the output.

use std::path::{Path, PathBuf};

use image::RgbaImage;
use serde::Deserialize;

use crate::raster::{BoxError, Raster, ink_box};
use crate::{Color, Track};

#[derive(Debug, Clone, Deserialize)]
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
    Text(Box<Text>),
}

const fn full() -> Track {
    Track::Const(1.0)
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
#[derive(Debug, Clone, Deserialize)]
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

#[derive(Debug, Clone, Deserialize)]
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

#[derive(Debug, Clone, Copy, Deserialize)]
pub struct Marker {
    pub color: Color,
    pub radius: f32,
    /// Space between the dot and the first letter.
    pub gap: f32,
}

#[derive(Debug, Clone, Copy, Deserialize)]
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
    Text {
        /// Each word's image (the whole line box, only that word visible) and start time.
        words: Vec<(usize, f32)>,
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
}

impl Overlay {
    pub(crate) fn prepare(
        &self,
        p: &Prepare<'_>,
        images: &mut Vec<RgbaImage>,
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
            Self::Text(text) => text.prepare(p, images)?,
        })
    }

    pub(crate) const fn opacity(&self) -> &Track {
        match self {
            Self::Rect { opacity, .. } | Self::Image { opacity, .. } => opacity,
            Self::Text(text) => &text.opacity,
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
            rect,
            rise: self.rise,
            opacity: self.opacity.clone(),
            marker,
            underline,
        })
    }
}

impl Prepared {
    /// Appends this element's sprites at time `t`, scaling stage pixels by `scale`.
    pub(crate) fn sprites(&self, t: f32, scale: f32, out: &mut Vec<Sprite>) {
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
                    opacity.at(t),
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
                    k * opacity.at(t),
                    blur * scale,
                );
            }
            Self::Text {
                words,
                rect,
                rise,
                opacity,
                marker,
                underline,
            } => {
                let o = opacity.at(t);
                for &(image, start) in words {
                    let (k, dy, blur) = rising(&Rise { at: start, ..*rise }, t);
                    push(
                        SpritePaint::Image(image),
                        px(*rect, dy),
                        k * o,
                        blur * scale,
                    );
                }
                if let Some((image, mrect)) = marker {
                    let first = words.iter().map(|w| w.1).fold(f32::INFINITY, f32::min);
                    let (k, dy, _) = rising(&Rise { at: first, ..*rise }, t);
                    push(SpritePaint::Image(*image), px(*mrect, dy), k * o, 0.0);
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
        }
    }

    pub(crate) fn max_sprites(&self) -> usize {
        match self {
            Self::Rect { .. } | Self::Image { .. } => 1,
            Self::Text {
                words,
                marker,
                underline,
                ..
            } => words.len() + usize::from(marker.is_some()) + usize::from(underline.is_some()),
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
        line(Side::Right).sprites(0.5, 2.0, &mut sprites);
        let [x0, y0, x1, y1] = sprites[0].rect;
        assert_eq!(
            (x1, y0, y1),
            (180.0, 100.0, 108.0),
            "anchored on the right, scaled by 2"
        );
        assert!(x0 > 20.0 && x0 < 180.0);
        sprites.clear();
        line(Side::Left).sprites(0.5, 2.0, &mut sprites);
        assert_eq!(sprites[0].rect[0], 20.0, "anchored on the left");
    }
}
