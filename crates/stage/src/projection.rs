//! CPU geometry for the stage shader. Keep near and far clipping in view space:
//! dividing by z first would mirror corners that are behind the camera.

use crate::{Quad, View, add, cross, dot, scale};

type Point = [f32; 3];

/// Projected outer rectangle in normalized screen coordinates, top left origin.
/// Bounds use [left, top, right, bottom]. Opacity and occlusion are separate.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Projection {
    /// Depth of the center along the viewing direction.
    pub depth: f32,
    /// Depth-clipped bounds, possibly beyond the image edges.
    pub bounds: Option<[f32; 4]>,
    /// Intersection of the polygon with the viewport, before decoration.
    pub visible_bounds: Option<[f32; 4]>,
}

/// A viewing ray parameterized by view depth.
#[derive(Debug, Clone, Copy)]
pub struct Ray {
    view: View,
    direction: Point,
}

fn sub(a: Point, b: Point) -> Point {
    add(a, scale(b, -1.0))
}

// Clip a convex polygon by a signed distance function.
fn clip<F: Fn(Point) -> f32>(polygon: &[Point], distance: F) -> Vec<Point> {
    let Some(mut start) = polygon.last().copied() else {
        return vec![];
    };

    let mut out = Vec::with_capacity(polygon.len() + 1);
    let mut a = distance(start);
    for &end in polygon {
        let b = distance(end);
        if (a >= 0.0) != (b >= 0.0) {
            out.push(add(start, scale(sub(end, start), a / (a - b))));
        }
        if b >= 0.0 {
            out.push(end);
        }
        start = end;
        a = b;
    }
    out
}

fn bounds(polygon: &[Point]) -> Option<[f32; 4]> {
    let mut prev = polygon.last()?;
    let mut area = 0.0;
    let mut lo = [f32::INFINITY; 2];
    let mut hi = [f32::NEG_INFINITY; 2];
    for p in polygon {
        area += prev[0] * p[1] - prev[1] * p[0];
        for i in 0..2 {
            lo[i] = lo[i].min(p[i]);
            hi[i] = hi[i].max(p[i]);
        }
        prev = p;
    }
    (area.abs() > 1e-10).then_some([lo[0], lo[1], hi[0], hi[1]])
}

impl View {
    /// Projects and clips a stage quad, ignoring transparency and occlusion.
    #[must_use]
    pub fn project(&self, quad: &Quad) -> Projection {
        let center = sub(quad.center, self.position);
        let mut polygon = Vec::with_capacity(4);
        for (u, v) in [(-1., -1.), (1., -1.), (1., 1.), (-1., 1.)] {
            let d = add(center, add(scale(quad.half_u, u), scale(quad.half_v, v)));
            polygon.push([dot(d, self.right), dot(d, self.up), dot(d, self.forward)]);
        }
        polygon = clip(&polygon, |p| p[2] - self.near);
        polygon = clip(&polygon, |p| self.far - p[2]);
        for p in &mut polygon {
            let h = p[2] * self.tan_half_vfov;
            p[0] = 0.5 + 0.5 * p[0] / (self.aspect * h);
            p[1] = 0.5 - 0.5 * p[1] / h;
        }
        let raw = bounds(&polygon);
        for i in 0..2 {
            polygon = clip(&polygon, |p| p[i]);
            polygon = clip(&polygon, |p| 1. - p[i]);
        }
        Projection {
            depth: dot(center, self.forward),
            bounds: raw,
            visible_bounds: bounds(&polygon),
        }
    }

    /// Cast a ray from a normalized screen position with top left origin.
    #[must_use]
    pub fn ray(&self, [x, y]: [f32; 2]) -> Ray {
        let right = scale(self.right, (2. * x - 1.) * self.tan_half_vfov * self.aspect);
        let up = scale(self.up, (1. - 2. * y) * self.tan_half_vfov);
        Ray {
            view: *self,
            direction: add(self.forward, add(right, up)),
        }
    }
}

impl Ray {
    /// View depth at the hit point. Respects rounded corners and depth clipping.
    /// This tests the shape, independent of the material or alpha.
    #[must_use]
    pub fn hit(&self, quad: &Quad) -> Option<f32> {
        let normal = cross(quad.half_u, quad.half_v);
        let origin = sub(self.view.position, quad.center);
        let z = -dot(origin, normal) / dot(self.direction, normal);
        if !(self.view.near..=self.view.far).contains(&z) {
            return None;
        }
        let p = add(origin, scale(self.direction, z));
        let [x, y] = [quad.half_u, quad.half_v].map(|a| {
            let len = dot(a, a).sqrt();
            (dot(p, a).abs() / len - len + quad.corner_radius).max(0.)
        });
        (x * x + y * y <= quad.corner_radius * quad.corner_radius).then_some(z)
    }
}
