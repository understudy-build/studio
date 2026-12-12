use super::{Scene, analysis};
use serde_json::{Value, json};
use understudy_build_stage::{Fill, Frame, Overlay, Quad, Stage};

fn surface(scene: &Scene, (frame, q): (&Frame, &Quad)) -> Value {
    let s = &scene.stage;
    let v = &frame.view;
    let current = &s.surfaces[q.surface];
    let projected = v.project(q);
    let extent = |b: [f32; 4]| {
        [
            b[0] * s.width as f32,
            b[1] * s.height as f32,
            b[2] * s.width as f32,
            b[3] * s.height as f32,
        ]
    };
    let obstruction = projected.visible_bounds.and_then(|b| {
        let ray = v.ray([f32::midpoint(b[0], b[2]), f32::midpoint(b[1], b[3])]);
        analysis::occluder(frame, (ray, q.surface)).map(|other| &s.surfaces[other].name)
    });
    let mut value = json!({
        "name":current.name, "position":q.center,"opacity":q.opacity,
        "depth":projected.depth,"bounds":projected.bounds.map(extent),
        "visible_bounds":projected.visible_bounds.map(extent),
        "in_frame":projected.visible_bounds.is_some(),
        "visible":projected.visible_bounds.is_some() && q.opacity>0.,
        "center_occluded_by":obstruction,
    });
    match &current.fill {
        Fill::Color { color } => value["color"] = json!(color.hex()),
        Fill::Textures { textures } => {
            let active = textures
                .partition_point(|texture| texture.from <= frame.time)
                .saturating_sub(1);
            let texture = &textures[active];
            value["texture"] = json!({"src":texture.src,"elapsed_sec":frame.time-texture.from,
                "start_sec":texture.start_sec,"loop":texture.looping});
            if let Some(w) = q.wipe {
                value["wipe"] = json!({"previous":textures[active.saturating_sub(1)].src,"boundary":w.boundary});
            }
            if q.detail.is_some()
                && let Some(detail) = &texture.detail
            {
                value["detail"] = json!(detail.src);
            }
        }
    }
    value
}

fn overlays(scene: &Scene, frame: u32) -> Vec<Value> {
    let s = &scene.stage;
    let sprites = s.sprites_at(frame, &scene.assets);
    s.overlay
        .iter()
        .enumerate()
        .map(|(i, overlay)| {
            let mut item = match overlay {
                Overlay::Cursor(cursor) => {
                    let clicks: Vec<_> = cursor
                        .clicks
                        .iter()
                        .filter(|click| (click.at * s.fps as f32).round() as u32 == frame)
                        .map(|click| json!({"at": click.at, "target": click.target}))
                        .collect();
                    json!({
                        "type": "cursor",
                        "hotspot": [cursor.x.at_frame(frame,s.fps),cursor.y.at_frame(frame,s.fps)],
                        "opacity": cursor.opacity.at_frame(frame,s.fps),
                        "click": !clicks.is_empty(),
                        "clicks": clicks,
                    })
                }
                Overlay::Text(text) => json!({
                    "type": "text", "text": text.text, "settled_bounds": scene.assets.text_ink(i),
                }),
                Overlay::Rect { .. } => json!({"type": "rect"}),
                Overlay::Image { src, .. } => json!({"type": "image", "src": src}),
                Overlay::Layer { src, .. } => json!({"type": "layer", "src": src}),
                Overlay::Ripple { .. } => json!({"type": "ripple"}),
                Overlay::Spotlight(_) => json!({"type": "spotlight"}),
            };
            let visible = sprites[i]
                .iter()
                .any(|p| in_frame(s, p.rect) && p.opacity > 0.);
            let bounds: Vec<_> = sprites[i]
                .iter()
                .take(64)
                .map(|p| json!({"bounds": p.rect, "opacity": p.opacity}))
                .collect();
            item["index"] = json!(i);
            item["visible"] = json!(visible);
            item["sprite_count"] = json!(sprites[i].len());
            item["sprites"] = json!(bounds);
            item
        })
        .collect()
}

fn in_frame(s: &Stage, [x, y, right, bottom]: [f32; 4]) -> bool {
    x < s.width as f32
        && y < s.height as f32
        && right > 0.
        && bottom > 0.
        && x < right
        && y < bottom
}

fn active_audio(scene: &Scene, time: f64) -> Vec<Value> {
    scene
        .stage
        .audio
        .iter()
        .zip(&scene.audio)
        .filter_map(|(clip, sound)| {
            let analysis::Sound::Scheduled(end) = sound else {
                return None;
            };
            let dt = time - clip.at;
            if dt < 0. || end.is_some_and(|until| time >= until) {
                return None;
            }
            let mut gain = clip.volume;
            if clip.fade_in_sec > 0. {
                gain *= (dt / clip.fade_in_sec).min(1.);
            }
            if let Some(duration) = clip.duration_sec
                && clip.fade_out_sec > 0.
            {
                gain *= ((duration - dt) / clip.fade_out_sec).clamp(0., 1.);
            }
            Some(json!({
                "src": clip.src, "at": clip.at, "elapsed_sec": dt, "start_sec": clip.start_sec,
                "end_sec": end, "loop": clip.looping, "gain": gain,
            }))
        })
        .collect()
}

pub(super) fn describe(scene: &Scene, index: u32) -> Value {
    let s = &scene.stage;
    let frame = scene.frame(index);
    let v = &frame.view;
    let surfaces: Vec<_> = frame
        .quads
        .iter()
        .map(|q| surface(scene, (&frame, q)))
        .collect();
    let seconds = f64::from(index) / f64::from(s.fps);
    let target: [f32; 3] = std::array::from_fn(|i| v.position[i] + v.forward[i] * v.focus);
    json!({
        "version": 1, "frame": index, "seconds": seconds, "fps": s.fps,
        "total_frames": s.total_frames(), "width": s.width, "height": s.height,
        "cut": s.cuts.binary_search(&index).is_ok(),
        "camera": {
            "position": v.position, "forward": v.forward, "up": v.up, "right": v.right,
            "target": target, "distance": v.focus, "focal_mm": 10.125 / v.tan_half_vfov,
            "aperture": v.coc_scale / s.height as f32,
        },
        "surfaces": surfaces, "overlay": overlays(scene,index),
        "audio": active_audio(scene,seconds), "diagnostics": analysis::diagnose(scene,Some(index)),
    })
}
