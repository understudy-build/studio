//! Human progress goes to stderr. Machine events are one JSON object per stdout line.

use std::{path::Path, time::Instant};

use serde_json::json;

#[derive(Clone, Copy)]
pub(super) struct Progress {
    pub json: bool,
    pub start: Instant,
    pub total: Option<u32>,
}

impl Progress {
    pub(super) fn update(self, frame: u32, done: u32) {
        if !done.is_multiple_of(60) && self.total != Some(done) && !(self.json && done == 1) {
            return;
        }
        let elapsed = self.start.elapsed().as_secs_f32();
        if self.json {
            println!(
                "{}",
                json!({"event":"progress","frame":frame,"done":done,
                "frames": self.total,"elapsed_sec":elapsed})
            );
        } else {
            let fps = done as f32 / elapsed.max(0.01);
            let of = self.total.map_or_else(String::new, |n| format!("/{n}"));
            eprintln!("rendered {done}{of} frames ({elapsed:.2}s, {fps:.1} fps)");
        }
    }

    pub(super) fn finish(self, path: &Path, frames: u32) {
        let elapsed = self.start.elapsed().as_secs_f32();
        if self.json {
            println!(
                "{}",
                json!({"event":"done","output":path,"frames":frames,"elapsed_sec":elapsed})
            );
        } else {
            println!(
                "rendered {frames} frames in {elapsed:.2}s -> {}",
                path.display()
            );
        }
    }
}
