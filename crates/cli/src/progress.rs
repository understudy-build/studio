//! Human progress goes to stderr. Machine events are one JSON object per stdout line.

use std::{path::Path, time::Instant};

use serde_json::json;

pub(super) struct Progress<'a> {
    pub json: bool,
    pub start: Instant,
    pub total: Option<u32>,
    pub sink: Option<&'a mut String>,
}

impl Progress<'_> {
    pub(super) fn update(&mut self, frame: u32, done: u32) {
        if !done.is_multiple_of(60) && self.total != Some(done) && !(self.json && done == 1) {
            return;
        }
        let elapsed = self.start.elapsed().as_secs_f32();
        if self.json {
            let line = json!({"event":"progress","frame":frame,"done":done,
                "frames": self.total,"elapsed_sec":elapsed})
            .to_string();
            if let Some(buf) = self.sink.as_deref_mut() {
                buf.push_str(&line);
                buf.push('\n');
            } else {
                println!("{line}");
            }
        } else if self.sink.is_none() {
            let fps = done as f32 / elapsed.max(0.01);
            let of = self.total.map_or_else(String::new, |n| format!("/{n}"));
            eprintln!("rendered {done}{of} frames ({elapsed:.2}s, {fps:.1} fps)");
        }
    }

    pub(super) fn finish(&mut self, path: &Path, frames: u32) {
        let elapsed = self.start.elapsed().as_secs_f32();
        if self.json {
            let line = json!({"event":"done","output":path,"frames":frames,"elapsed_sec":elapsed})
                .to_string();
            if let Some(buf) = self.sink.as_deref_mut() {
                buf.push_str(&line);
                buf.push('\n');
            } else {
                println!("{line}");
            }
        } else if let Some(buf) = self.sink.as_deref_mut() {
            let line = format!(
                "rendered {frames} frames in {elapsed:.2}s -> {}\n",
                path.display()
            );
            buf.push_str(&line);
        } else {
            println!(
                "rendered {frames} frames in {elapsed:.2}s -> {}",
                path.display()
            );
        }
    }
}
