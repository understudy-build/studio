//! Interactive stage review. Keep a working scene across saves and failed edits.

use std::{
    collections::BTreeMap,
    fs,
    io::{self, BufRead as _, IsTerminal as _, Write as _},
    path::{Path, PathBuf},
    sync::mpsc,
    time::{Duration, SystemTime},
};

use image::{ImageFormat, RgbaImage};
use serde_json::json;
use understudy_build_lens::{GpuContext, StageEngine};
use understudy_build_stage::{
    Assets, MediaKind, MotionTrack, Stage, classify_media_path, list_sequence_frames,
};

use crate::{
    CliError, Review, StageArgs, ensure_parent_dir, inspect, load_motion_track, load_stage,
};

type Snapshot = BTreeMap<PathBuf, Option<(SystemTime, u64)>>;

fn snapshot(inputs: &[PathBuf]) -> Snapshot {
    let mut files = Snapshot::new();
    for path in inputs {
        if classify_media_path(path) == MediaKind::Sequence {
            for frame in list_sequence_frames(path).unwrap_or_default() {
                files.insert(frame.clone(), stamp(&frame));
            }
        }
        files.insert(path.clone(), stamp(path));
    }
    files
}

fn stamp(path: &Path) -> Option<(SystemTime, u64)> {
    let metadata = fs::metadata(path).ok()?;
    Some((metadata.modified().ok()?, metadata.len()))
}

struct Session<'a> {
    args: &'a StageArgs,
    gpu: GpuContext,
    stage: Stage,
    assets: Assets,
    motion: Option<MotionTrack>,
    engine: StageEngine,
    index: u32,
    output: PathBuf,
    inputs: Vec<PathBuf>,
    loaded: Snapshot,
}

fn inputs(args: &StageArgs, stage: &Stage) -> Vec<PathBuf> {
    let mut files =
        inspect::dependencies(stage, args.stage.parent().unwrap_or_else(|| Path::new(".")));
    files.push(args.stage.clone());
    files.extend(args.motion.iter().cloned());
    files
}

fn asset_stamps(args: &StageArgs, state: &Snapshot) -> Snapshot {
    let mut assets = state.clone();
    assets.remove(&args.stage);
    if let Some(path) = &args.motion {
        assets.remove(path);
    }
    assets
}

fn check_output(output: &Path, inputs: &Snapshot) -> Result<(), CliError> {
    let path = std::path::absolute(output)?;
    let parent = path.parent().and_then(|dir| dir.canonicalize().ok());
    let existing = output.canonicalize().ok();
    if inputs.keys().any(|p| {
        p.canonicalize()
            .is_ok_and(|src| Some(&src) == existing.as_ref() || Some(&src) == parent.as_ref())
    }) {
        return Err(CliError::Usage(
            "live preview cannot replace an input".into(),
        ));
    }
    Ok(())
}

impl Session<'_> {
    fn reload(&mut self, previous: &mut Snapshot) -> Result<(), CliError> {
        let stage = load_stage(self.args)?;
        // Track new references even if the editor saves the JSON before the asset.
        let next = inputs(self.args, &stage);
        if next != self.inputs {
            self.inputs = next;
            *previous = snapshot(&self.inputs);
        }
        check_output(&self.output, previous)?;

        let motion = load_motion_track(self.args.motion.as_deref(), &stage)?;
        let images = asset_stamps(self.args, previous);
        if self.loaded != images
            || self.stage.background != stage.background
            || !stage.shares_assets(&self.stage)
        {
            self.refresh(&stage)?;
            self.loaded = images;
        }
        self.index = self.index.min(stage.total_frames() - 1);
        self.stage = stage;
        self.motion = motion;
        Ok(())
    }

    fn refresh(&mut self, stage: &Stage) -> Result<(), CliError> {
        let base = self.args.stage.parent().unwrap_or_else(|| Path::new("."));
        let assets = stage.prepare(base, self.args.svg_scale * self.args.scale)?;
        let compatible = self.stage.width == stage.width
            && self.stage.height == stage.height
            && self.stage.background == stage.background
            && self.stage.surfaces.len() == stage.surfaces.len()
            && self.assets.shader == assets.shader
            && self.assets.bindings == assets.bindings
            && self.assets.max_sprites() == assets.max_sprites()
            && self.assets.images.len() == assets.images.len()
            && self
                .assets
                .images
                .iter()
                .zip(&assets.images)
                .all(|(a, b)| a.dimensions() == b.dimensions());
        if compatible {
            for (slot, (old, new)) in self.assets.images.iter().zip(&assets.images).enumerate() {
                if old != new || self.assets.is_dynamic(slot) {
                    self.engine.update_image(slot, new)?;
                }
            }
        } else {
            self.engine = StageEngine::new(self.gpu.clone(), stage, &assets, self.args.finish)?;
        }
        self.assets = assets;
        Ok(())
    }

    fn show(&mut self) -> Result<(), CliError> {
        let img = Review {
            stage: &self.stage,
            assets: &self.assets,
            engine: &mut self.engine,
            motion: self.motion.as_ref(),
        }
        .frame(self.index)?;
        let tmp = self
            .output
            .with_extension(format!("{}.tmp", std::process::id()));
        let mut file = fs::File::create_new(&tmp)?;
        let save = img.write_to(&mut file, ImageFormat::Png);
        drop(file);
        if let Err(err) = save
            .map_err(CliError::from)
            .and_then(|()| Ok(fs::rename(&tmp, &self.output)?))
        {
            drop(fs::remove_file(tmp));
            return Err(err);
        }
        if self.args.json {
            println!(
                "{}",
                json!({"event":"still","frame":self.index,"frames":self.stage.total_frames(),"output":self.output})
            );
        } else {
            if io::stdout().is_terminal() {
                draw(&img)?;
            }
            println!(
                "Frame {} of {}  ·  {:.3}s  ·  {}",
                self.index,
                self.stage.total_frames(),
                self.index as f32 / self.stage.fps as f32,
                self.output.display()
            );
            println!("Enter a frame, a percentage, + or - to step, or q to quit.");
        }
        Ok(())
    }

    fn seek(&mut self, command: &str) -> Result<(), CliError> {
        let last = self.stage.total_frames() - 1;
        let index = match command {
            "+" => Some((self.index + 1).min(last)),
            "-" => Some(self.index.saturating_sub(1)),
            value if value.ends_with('%') => value
                .trim_end_matches('%')
                .parse::<u32>()
                .ok()
                .filter(|p| *p <= 100)
                .map(|p| (f64::from(last) * f64::from(p) / 100.0).round() as u32),
            value => value.parse().ok(),
        };
        self.index = index.filter(|i| *i <= last).ok_or_else(|| {
            CliError::Usage(format!("expected frame 0..={last}, 0%..100%, +, - or q"))
        })?;
        self.show()
    }
}

fn draw(img: &RgbaImage) -> Result<(), CliError> {
    let scale = (80.0 / f64::from(img.width())).min(40.0 / f64::from(img.height()));
    let pixels = |n| (scale * f64::from(n)).round().max(1.0) as u32;
    let thumb = image::imageops::thumbnail(img, pixels(img.width()), pixels(img.height()));
    let mut terminal = io::stdout().lock();
    write!(terminal, "\x1b[2J\x1b[H")?;
    for y in (0..thumb.height()).step_by(2) {
        for x in 0..thumb.width() {
            let [r, g, b, _] = thumb[(x, y)].0;
            let [red, green, blue, _] = thumb[(x, (y + 1).min(thumb.height() - 1))].0;
            write!(
                terminal,
                "\x1b[38;2;{r};{g};{b};48;2;{red};{green};{blue}m▀"
            )?;
        }
        writeln!(terminal, "\x1b[0m")?;
    }
    Ok(())
}

pub(super) fn run(args: &StageArgs) -> Result<(), CliError> {
    if args.motion.as_deref() == Some(Path::new("-")) {
        return Err(CliError::Usage(
            "--watch reads commands from stdin, use a motion file".into(),
        ));
    }
    let stage = load_stage(args)?;
    let base = args.stage.parent().unwrap_or_else(|| Path::new("."));
    let output = args
        .out
        .clone()
        .unwrap_or_else(|| base.join("review/live.png"));
    if !output
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
    {
        return Err(CliError::Usage("--watch needs a PNG output".into()));
    }
    let index = args
        .selection
        .resolve(stage.total_frames(), Some(&output))?
        .range()
        .start;
    let inputs = inputs(args, &stage);
    ensure_parent_dir(&output)?;
    let mut previous = snapshot(&inputs);
    check_output(&output, &previous)?;
    let loaded = asset_stamps(args, &previous);
    let motion = load_motion_track(args.motion.as_deref(), &stage)?;
    let assets = stage.prepare(base, args.svg_scale * args.scale)?;
    let gpu = GpuContext::new()?;
    let engine = StageEngine::new(gpu.clone(), &stage, &assets, args.finish)?;
    let mut session = Session {
        args,
        gpu,
        stage,
        assets,
        motion,
        engine,
        index,
        output,
        inputs,
        loaded,
    };
    session.show()?;

    let (send, recv) = mpsc::channel();
    std::thread::spawn(move || {
        for line in io::stdin().lock().lines().map_while(Result::ok) {
            if send.send(line).is_err() {
                break;
            }
        }
    });
    let interval = Duration::from_millis(150);
    loop {
        let result = match recv.recv_timeout(interval) {
            Ok(line) if line.trim() == "q" => return Ok(()),
            Ok(line) => session.seek(line.trim()),
            Err(mpsc::RecvTimeoutError::Disconnected) => return Ok(()),
            Err(mpsc::RecvTimeoutError::Timeout) => {
                let current = snapshot(&session.inputs);
                if current == previous {
                    continue;
                }
                previous = current;
                session.reload(&mut previous).and_then(|()| session.show())
            }
        };
        if let Err(error) = result {
            if args.json {
                println!("{}", json!({"event":"error","message":error.to_string()}));
            } else {
                eprintln!("preview: {error}");
            }
        }
    }
}
