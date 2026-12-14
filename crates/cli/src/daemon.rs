//! Transparent resident warm GPU and Node 24 daemon for sub-50ms interactive operations.
//!
//! Keeps one Metal/Vulkan `GpuContext`, bounded LRU caches of compiled `StageEngine` and
//! `PipeEngine` pipelines, and a warm Node 24 `worker.mjs` process alive across CLI invocations.
//! Locking order is strictly `worker` -> (IPC callback) -> `gpu`, never `gpu` -> `worker`.

use std::fs;
use std::io::{self, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, ChildStdout, Command, ExitCode, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, UNIX_EPOCH};

use clap::Subcommand;
use image::RgbaImage;
use serde::{Deserialize, Serialize};
use understudy_build_lens::{
    Finish, GpuContext, PipeConfig, PipeEngine, PipeFormat, StageEngine, Tone,
};
use understudy_build_qc::{VideoQcConfig, verify_video};
use understudy_build_stage::{Assets, Stage};

use crate::{
    Cli, CliError, CliPixelFormat, CliTone, Commands, DEFAULT_SHEET_GAP_PX, Encode, Export, Film,
    Mix, OpenedPipe, OverlayFeed, PipeArgs, Progress, Review, SceneAudio, StageArgs, Video,
    decode_images_parallel, diagnostics, ensure_parent_dir, inspect, load_motion_track,
    load_timeline, open_pipe_input, project, render_project_request, resolve_sheet_options,
    save_contact_sheet, save_png_fast, spawn_ffmpeg, transcode_web_mp4, validate_stage_args,
    vision,
};

#[derive(Clone, Copy, Subcommand)]
pub(super) enum DaemonAction {
    /// Show whether the background daemon is running and what caches are warm.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Stop the running background daemon cleanly.
    Stop {
        #[arg(long)]
        json: bool,
    },
}

#[cfg(not(unix))]
pub(super) fn try_dispatch() -> Option<ExitCode> {
    None
}

#[cfg(not(unix))]
pub(super) fn serve() -> Result<(), CliError> {
    Err(CliError::Usage(
        "background daemon is only supported on Unix platforms".to_owned(),
    ))
}

#[cfg(not(unix))]
pub(super) fn cmd_daemon(action: DaemonAction) -> Result<(), CliError> {
    match action {
        DaemonAction::Status { json } => {
            if json {
                println!(
                    "{}",
                    serde_json::json!({"running": false, "supported": false})
                );
            } else {
                println!("daemon not supported on this platform");
            }
            Ok(())
        }
        DaemonAction::Stop { .. } => Ok(()),
    }
}

#[cfg(unix)]
mod unix_impl {
    use super::{
        Arc, Assets, AtomicBool, AtomicU64, AtomicUsize, BufReader, Child, ChildStdin, ChildStdout,
        Cli, CliError, CliPixelFormat, CliTone, Command, Commands, DEFAULT_SHEET_GAP_PX,
        DaemonAction, Deserialize, Duration, Encode, ExitCode, Export, Film, Finish, GpuContext,
        Instant, Mix, Mutex, OpenedPipe, Ordering, OverlayFeed, Path, PathBuf, PipeArgs,
        PipeConfig, PipeEngine, PipeFormat, Progress, Review, RgbaImage, SceneAudio, Serialize,
        Stage, StageArgs, StageEngine, Stdio, Tone, UNIX_EPOCH, Video, VideoQcConfig,
        decode_images_parallel, diagnostics, ensure_parent_dir, fs, inspect, io, load_motion_track,
        load_timeline, open_pipe_input, project, render_project_request, resolve_sheet_options,
        save_contact_sheet, save_png_fast, spawn_ffmpeg, transcode_web_mp4, validate_stage_args,
        verify_video, vision,
    };
    use clap::Parser as _;
    use std::collections::hash_map::DefaultHasher;
    use std::fmt::Write as _;
    use std::hash::{Hash as _, Hasher as _};
    use std::io::{BufRead as _, Write as _};
    use std::os::unix::fs::DirBuilderExt as _;
    use std::os::unix::net::{UnixListener, UnixStream};

    const MAX_CACHED_STAGES: usize = 4;
    const MAX_CACHED_PIPES: usize = 4;
    const DEFAULT_IDLE_SEC: u64 = 120;

    #[derive(Serialize, Deserialize)]
    #[serde(tag = "op", rename_all = "snake_case")]
    enum WireRequest {
        Status,
        Shutdown,
        Run {
            cwd: PathBuf,
            args: Vec<String>,
            studio_cache: Option<String>,
            #[serde(default)]
            from_worker: bool,
        },
    }

    #[derive(Deserialize)]
    struct WorkerCallback {
        cwd: PathBuf,
        args: Vec<String>,
        studio_cache: Option<String>,
        #[serde(default)]
        from_worker: bool,
    }

    #[derive(Serialize, Deserialize)]
    struct WireResponse {
        code: i32,
        stdout: String,
        stderr: String,
        #[serde(default)]
        fallback: bool,
    }

    impl WireResponse {
        const fn ok(stdout: String, stderr: String) -> Self {
            Self {
                code: 0,
                stdout,
                stderr,
                fallback: false,
            }
        }

        const fn err(stdout: String, stderr: String) -> Self {
            Self {
                code: 1,
                stdout,
                stderr,
                fallback: false,
            }
        }

        const fn fallback() -> Self {
            Self {
                code: 0,
                stdout: String::new(),
                stderr: String::new(),
                fallback: true,
            }
        }
    }

    #[derive(Serialize)]
    struct WorkerMessage<'a> {
        id: u64,
        req: &'a serde_json::Value,
        cwd: &'a Path,
        studio_cache: Option<&'a str>,
    }

    #[derive(Deserialize)]
    struct WorkerReply {
        code: i32,
        stdout: String,
        stderr: String,
    }

    fn daemon_disabled() -> bool {
        std::env::var_os("STUDIO_NO_DAEMON")
            .is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"))
    }

    fn fnv1a_64(bytes: &[u8]) -> u64 {
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for &b in bytes {
            h ^= u64::from(b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    }

    fn executable_fingerprint() -> Result<(PathBuf, u64), CliError> {
        let exe = std::env::current_exe()?;
        let canonical = exe.canonicalize().unwrap_or_else(|_| exe.clone());
        let meta = fs::metadata(&canonical)?;
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        let user = std::env::var("USER").unwrap_or_default();
        let home = std::env::var("HOME").unwrap_or_default();
        let seed = format!(
            "{}|{}|{}|{}|{}",
            canonical.display(),
            mtime_ns,
            meta.len(),
            user,
            home
        );
        Ok((canonical, fnv1a_64(seed.as_bytes())))
    }

    fn socket_path() -> Result<PathBuf, CliError> {
        let (_, hash) = executable_fingerprint()?;
        let candidate = std::env::temp_dir().join(format!("studio-d-{hash:016x}.sock"));
        if candidate.as_os_str().len() <= 96 {
            return Ok(candidate);
        }
        let dir = PathBuf::from(format!("/tmp/studio-d-{hash:012x}"));
        Ok(dir.join("s.sock"))
    }

    fn should_use_daemon(args: &[String]) -> bool {
        let Some(cmd) = args.first().map(String::as_str) else {
            return false;
        };
        if args
            .iter()
            .any(|a| a == "-h" || a == "--help" || a == "-V" || a == "--version")
        {
            return false;
        }
        match cmd {
            "export" | "draft" | "diff" | "variants" | "pack" | "verify" | "ingest" | "beats"
            | "sound" | "inspect" | "explain" | "review" | "sheet" | "qc" => true,
            "render" => !args.iter().any(|a| a == "--raw"),
            "stage" => {
                if args.iter().any(|a| a == "--watch") {
                    return false;
                }
                !args
                    .windows(2)
                    .any(|pair| pair[0] == "--motion" && pair[1] == "-")
            }
            "pipe" => {
                let has_raw_file = args
                    .iter()
                    .any(|a| a == "--input-raw" || a.starts_with("--input-raw="));
                let has_input_file = args
                    .windows(2)
                    .any(|pair| pair[0] == "--input" && pair[1] != "-")
                    || args
                        .iter()
                        .any(|a| a.starts_with("--input=") && a != "--input=-");
                has_raw_file || has_input_file
            }
            _ => false,
        }
    }

    fn send_wire(sock: &Path, request: &WireRequest) -> io::Result<WireResponse> {
        let mut stream = UnixStream::connect(sock)?;
        let mut payload = serde_json::to_vec(request)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        payload.push(b'\n');
        stream.write_all(&payload)?;
        stream.flush()?;
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line)?;
        if line.is_empty() {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "daemon closed connection",
            ));
        }
        serde_json::from_str(&line).map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))
    }

    fn connect_or_spawn(sock: &Path) -> Option<UnixStream> {
        if let Ok(stream) = UnixStream::connect(sock) {
            return Some(stream);
        }
        let exe = std::env::current_exe().ok()?;
        let mut cmd = Command::new(exe);
        cmd.arg("__daemon")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        drop(cmd.spawn());
        let deadline = Instant::now() + Duration::from_millis(200);
        while Instant::now() < deadline {
            if let Ok(stream) = UnixStream::connect(sock) {
                return Some(stream);
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        None
    }

    pub(crate) fn try_dispatch() -> Option<ExitCode> {
        if daemon_disabled() {
            return None;
        }
        let args: Vec<String> = std::env::args().skip(1).collect();
        if !should_use_daemon(&args) {
            return None;
        }
        let sock = socket_path().ok()?;
        let mut stream = connect_or_spawn(&sock)?;
        let cwd = std::env::current_dir().ok()?;
        let studio_cache = std::env::var("STUDIO_CACHE").ok();
        let req = WireRequest::Run {
            cwd,
            args,
            studio_cache,
            from_worker: false,
        };
        let mut payload = serde_json::to_vec(&req).ok()?;
        payload.push(b'\n');
        stream.write_all(&payload).ok()?;
        stream.flush().ok()?;
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let resp: WireResponse = serde_json::from_str(&line).ok()?;
        if resp.fallback {
            return None;
        }
        if !resp.stdout.is_empty() {
            drop(io::stdout().write_all(resp.stdout.as_bytes()));
        }
        if !resp.stderr.is_empty() {
            drop(io::stderr().write_all(resp.stderr.as_bytes()));
        }
        Some(if resp.code == 0 {
            ExitCode::SUCCESS
        } else {
            ExitCode::FAILURE
        })
    }

    pub(crate) fn cmd_daemon(action: DaemonAction) -> Result<(), CliError> {
        let sock = socket_path()?;
        match action {
            DaemonAction::Status { json } => {
                if let Ok(resp) = send_wire(&sock, &WireRequest::Status) {
                    if json {
                        print!("{}", resp.stdout);
                    } else if let Ok(v) = serde_json::from_str::<serde_json::Value>(&resp.stdout) {
                        println!(
                            "running (pid {}, uptime {}ms, gpu_warm={}, worker_warm={}, stages={}, pipes={})",
                            v["pid"],
                            v["uptime_ms"],
                            v["gpu_warm"],
                            v["worker_warm"],
                            v["cached_stages"],
                            v["cached_pipes"],
                        );
                    } else {
                        print!("{}", resp.stdout);
                    }
                } else if json {
                    println!("{}", serde_json::json!({"running": false}));
                } else {
                    println!("not running");
                }
            }
            DaemonAction::Stop { json } => {
                let stopped = send_wire(&sock, &WireRequest::Shutdown).is_ok();
                if stopped {
                    let deadline = Instant::now() + Duration::from_secs(2);
                    while sock.exists() && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(5));
                    }
                }
                if json {
                    println!("{}", serde_json::json!({"stopped": stopped}));
                } else if stopped {
                    println!("daemon stopped");
                } else {
                    println!("daemon not running");
                }
            }
        }
        Ok(())
    }

    struct CachedStage {
        key: u64,
        prepared: Option<(Stage, Assets)>,
        engine: StageEngine,
        last_used: u64,
    }

    #[derive(Clone, Copy, PartialEq, Eq)]
    struct PipeKey {
        width: u32,
        height: u32,
        format_tag: u8,
        grain_bits: u32,
        halation_bits: u32,
        vignette_bits: u32,
        tone_tag: u8,
        chromatic_aberration: bool,
        has_overlay: bool,
    }

    impl PipeKey {
        const fn new(
            dims: (u32, u32),
            format: PipeFormat,
            finish: Finish,
            chromatic_aberration: bool,
            has_overlay: bool,
        ) -> Self {
            let format_tag = match format {
                PipeFormat::Rgba8Srgb => 0,
                PipeFormat::Rgba16Float {
                    depth_of_field: false,
                } => 1,
                PipeFormat::Rgba16Float {
                    depth_of_field: true,
                } => 2,
            };
            let tone_tag = match finish.tone {
                Tone::Neutral => 0,
                Tone::Film => 1,
            };
            Self {
                width: dims.0,
                height: dims.1,
                format_tag,
                grain_bits: finish.grain_strength.to_bits(),
                halation_bits: finish.halation.to_bits(),
                vignette_bits: finish.vignette.to_bits(),
                tone_tag,
                chromatic_aberration,
                has_overlay,
            }
        }
    }

    struct CachedPipe {
        key: PipeKey,
        engine: PipeEngine,
        last_used: u64,
    }

    #[derive(Default)]
    struct GpuCache {
        gpu: Option<GpuContext>,
        tick: u64,
        stages: Vec<CachedStage>,
        pipes: Vec<CachedPipe>,
    }

    impl GpuCache {
        fn gpu(&mut self) -> Result<GpuContext, CliError> {
            if let Some(ctx) = &self.gpu {
                return Ok(ctx.clone());
            }
            let ctx = GpuContext::new()?;
            self.gpu = Some(ctx.clone());
            Ok(ctx)
        }

        const fn next_tick(&mut self) -> u64 {
            self.tick += 1;
            self.tick
        }

        fn get_or_build_stage(
            &mut self,
            key: u64,
            stage: Stage,
            base: &Path,
            svg_scale: f32,
            finish: Finish,
        ) -> Result<&mut CachedStage, CliError> {
            let tick = self.next_tick();
            if let Some(pos) = self.stages.iter().position(|e| e.key == key) {
                self.stages[pos].last_used = tick;
                if self.stages[pos].prepared.is_none() {
                    let assets = stage.prepare(base, svg_scale)?;
                    self.stages[pos].prepared = Some((stage, assets));
                }
                return Ok(&mut self.stages[pos]);
            }
            let gpu = self.gpu()?;
            let assets = stage.prepare(base, svg_scale)?;
            let engine = StageEngine::new(gpu, &stage, &assets, finish)?;
            if self.stages.len() >= MAX_CACHED_STAGES
                && let Some((evict_idx, _)) = self
                    .stages
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, e)| e.last_used)
            {
                self.stages.swap_remove(evict_idx);
            }
            self.stages.push(CachedStage {
                key,
                prepared: Some((stage, assets)),
                engine,
                last_used: tick,
            });
            let idx = self.stages.len() - 1;
            Ok(&mut self.stages[idx])
        }

        fn get_or_build_review_engine(
            &mut self,
            key: u64,
            stage: &Stage,
            assets: &Assets,
        ) -> Result<&mut StageEngine, CliError> {
            let tick = self.next_tick();
            if let Some(pos) = self.stages.iter().position(|e| e.key == key) {
                self.stages[pos].last_used = tick;
                return Ok(&mut self.stages[pos].engine);
            }
            let gpu = self.gpu()?;
            let engine = StageEngine::new(gpu, stage, assets, vision::REVIEW_FINISH)?;
            if self.stages.len() >= MAX_CACHED_STAGES
                && let Some((evict_idx, _)) = self
                    .stages
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, e)| e.last_used)
            {
                self.stages.swap_remove(evict_idx);
            }
            self.stages.push(CachedStage {
                key,
                prepared: None,
                engine,
                last_used: tick,
            });
            let idx = self.stages.len() - 1;
            Ok(&mut self.stages[idx].engine)
        }

        fn get_or_build_pipe(
            &mut self,
            config: PipeConfig,
            has_overlay: bool,
        ) -> Result<&mut PipeEngine, CliError> {
            let key = PipeKey::new(
                (config.width, config.height),
                config.format,
                config.finish,
                config.chromatic_aberration,
                has_overlay,
            );
            let tick = self.next_tick();
            if let Some(pos) = self.pipes.iter().position(|e| e.key == key) {
                self.pipes[pos].last_used = tick;
                return Ok(&mut self.pipes[pos].engine);
            }
            let gpu = self.gpu()?;
            let mut engine = PipeEngine::new(gpu, config)?;
            if has_overlay {
                engine.enable_overlay();
            }
            if self.pipes.len() >= MAX_CACHED_PIPES
                && let Some((evict_idx, _)) = self
                    .pipes
                    .iter()
                    .enumerate()
                    .min_by_key(|(_, e)| e.last_used)
            {
                self.pipes.swap_remove(evict_idx);
            }
            self.pipes.push(CachedPipe {
                key,
                engine,
                last_used: tick,
            });
            let idx = self.pipes.len() - 1;
            Ok(&mut self.pipes[idx].engine)
        }
    }

    struct NodeWorker {
        child: Child,
        stdin: ChildStdin,
        stdout: BufReader<ChildStdout>,
        next_id: u64,
    }

    impl NodeWorker {
        fn spawn(runtime_dir: &Path, exe: &Path, sock: &Path) -> Result<Self, CliError> {
            let mut child = Command::new("node")
                .arg(runtime_dir.join("worker.mjs"))
                .env("STUDIO_VERSION", env!("CARGO_PKG_VERSION"))
                .env("STUDIO_BIN", exe)
                .env("STUDIO_WARM_WORKER", "1")
                .env("STUDIO_DAEMON_SOCK", sock)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .map_err(|e| {
                    CliError::Usage(format!("film projects require Node.js 24+ on PATH ({e})"))
                })?;
            let stdin = child
                .stdin
                .take()
                .ok_or_else(|| CliError::Usage("worker stdin unavailable".to_owned()))?;
            let stdout = child
                .stdout
                .take()
                .ok_or_else(|| CliError::Usage("worker stdout unavailable".to_owned()))?;
            Ok(Self {
                child,
                stdin,
                stdout: BufReader::new(stdout),
                next_id: 0,
            })
        }

        fn call(
            &mut self,
            req: &serde_json::Value,
            cwd: &Path,
            studio_cache: Option<&str>,
        ) -> Result<WireResponse, CliError> {
            self.next_id += 1;
            let msg = WorkerMessage {
                id: self.next_id,
                req,
                cwd,
                studio_cache,
            };
            let mut bytes = serde_json::to_vec(&msg)?;
            bytes.push(b'\n');
            self.stdin.write_all(&bytes)?;
            self.stdin.flush()?;
            let mut line = String::new();
            let n = self.stdout.read_line(&mut line)?;
            if n == 0 {
                return Err(CliError::Usage(
                    "warm Node worker exited unexpectedly".to_owned(),
                ));
            }
            let reply: WorkerReply = serde_json::from_str(&line)?;
            Ok(WireResponse {
                code: reply.code,
                stdout: reply.stdout,
                stderr: reply.stderr,
                fallback: false,
            })
        }

        fn shutdown(&mut self) {
            drop(self.child.kill());
            drop(self.child.wait());
        }
    }

    struct DaemonState {
        gpu: Mutex<GpuCache>,
        worker: Mutex<Option<NodeWorker>>,
        active: AtomicUsize,
        last_activity_ms: AtomicU64,
        shutdown: AtomicBool,
        started_at: Instant,
        sock_path: PathBuf,
        runtime_dir: PathBuf,
        exe_path: PathBuf,
    }

    impl DaemonState {
        fn touch(&self) {
            let ms = self.started_at.elapsed().as_millis() as u64;
            self.last_activity_ms.store(ms, Ordering::Relaxed);
        }

        fn run_worker(
            &self,
            req: &serde_json::Value,
            cwd: &Path,
            studio_cache: Option<&str>,
        ) -> Result<WireResponse, CliError> {
            let mut guard = self
                .worker
                .lock()
                .map_err(|err| CliError::Usage(format!("worker mutex poisoned: {err}")))?;
            if guard.is_none() {
                *guard = Some(NodeWorker::spawn(
                    &self.runtime_dir,
                    &self.exe_path,
                    &self.sock_path,
                )?);
            }
            let result = guard
                .as_mut()
                .ok_or_else(|| CliError::Usage("worker unavailable".to_owned()))?
                .call(req, cwd, studio_cache);
            if result.is_ok() {
                drop(guard);
                return result;
            }
            if let Some(mut dead) = guard.take() {
                dead.shutdown();
            }
            let mut fresh = NodeWorker::spawn(&self.runtime_dir, &self.exe_path, &self.sock_path)?;
            let retry = fresh.call(req, cwd, studio_cache);
            if retry.is_ok() {
                *guard = Some(fresh);
            } else {
                fresh.shutdown();
            }
            drop(guard);
            retry
        }
    }

    fn resolve_in(cwd: &Path, path: PathBuf) -> PathBuf {
        if path.is_absolute() {
            path
        } else {
            cwd.join(path)
        }
    }

    fn resolve_opt(cwd: &Path, path: Option<PathBuf>) -> Option<PathBuf> {
        path.map(|p| resolve_in(cwd, p))
    }

    fn stage_cache_key(
        stage_bytes: &[u8],
        stage: &Stage,
        base: &Path,
        scale: f32,
        svg_scale: f32,
        finish: Finish,
    ) -> u64 {
        let mut hasher = DefaultHasher::new();
        stage_bytes.hash(&mut hasher);
        scale.to_bits().hash(&mut hasher);
        svg_scale.to_bits().hash(&mut hasher);
        finish.grain_strength.to_bits().hash(&mut hasher);
        finish.halation.to_bits().hash(&mut hasher);
        finish.vignette.to_bits().hash(&mut hasher);
        let tone_tag: u8 = match finish.tone {
            Tone::Neutral => 0,
            Tone::Film => 1,
        };
        tone_tag.hash(&mut hasher);

        let mut deps = inspect::dependencies(stage, base);
        deps.sort();
        deps.dedup();
        for dep in deps {
            dep.hash(&mut hasher);
            if let Ok(meta) = fs::metadata(&dep) {
                meta.len().hash(&mut hasher);
                let mtime = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos());
                mtime.hash(&mut hasher);
                if meta.is_dir()
                    && let Ok(entries) = fs::read_dir(&dep)
                {
                    entries.count().hash(&mut hasher);
                }
            } else {
                0_u8.hash(&mut hasher);
            }
        }
        hasher.finish()
    }

    fn format_cli_error(err: &CliError, json: bool) -> WireResponse {
        if matches!(err, CliError::Reported) {
            return WireResponse::err(String::new(), String::new());
        }
        let stderr = if json {
            format!("{}\n", diagnostics::error(err))
        } else {
            format!("error: {err}\n")
        };
        WireResponse::err(String::new(), stderr)
    }

    fn run_stage_in_daemon(state: &DaemonState, args: &StageArgs) -> Result<String, CliError> {
        validate_stage_args(args)?;
        let t0 = Instant::now();
        let stage_bytes = fs::read(&args.stage)?;
        let mut parsed_stage: Stage = serde_json::from_slice(&stage_bytes)?;
        if let Some(ov_path) = &args.overlay {
            parsed_stage
                .overlay
                .push(understudy_build_stage::Overlay::Layer {
                    src: ov_path.clone(),
                    rect: None,
                    from: 0.0,
                    until: None,
                    fps: None,
                    looping: false,
                    start_sec: 0.0,
                    opacity: understudy_build_stage::Track::Const(1.0),
                });
        }
        parsed_stage.scale(args.scale);
        parsed_stage.validate()?;
        let dims = (parsed_stage.width, parsed_stage.height);
        let base = args.stage.parent().unwrap_or_else(|| Path::new("."));

        let export = args
            .selection
            .resolve(parsed_stage.total_frames(), args.out.as_deref())?;
        let range = export.range();
        if args.out.is_none() && args.selection.has_bounds() {
            return Err(CliError::Usage("--from and --to require --out".into()));
        }
        let mp4 = args
            .out
            .as_ref()
            .filter(|_| matches!(export, Export::Film(_)));
        if mp4.is_some() && !(dims.0.is_multiple_of(8) && dims.1.is_multiple_of(2)) {
            return Err(CliError::Usage(format!(
                "MP4 output needs a width divisible by 8 and an even height (got {}x{})",
                dims.0, dims.1
            )));
        }

        let preloaded_motion = if args.at.is_empty() && matches!(export, Export::Film(_)) {
            None
        } else {
            load_motion_track(args.motion.as_deref(), &parsed_stage)?
        };

        let key = stage_cache_key(
            &stage_bytes,
            &parsed_stage,
            base,
            args.scale,
            args.svg_scale,
            args.finish,
        );
        let mut guard = state
            .gpu
            .lock()
            .map_err(|err| CliError::Usage(format!("GPU mutex poisoned: {err}")))?;
        let entry = guard.get_or_build_stage(
            key,
            parsed_stage,
            base,
            args.svg_scale * args.scale,
            args.finish,
        )?;
        let Some((cached_stage, cached_assets)) = entry.prepared.as_ref() else {
            return Err(CliError::Usage("cached stage missing assets".to_owned()));
        };
        let mut review = Review {
            stage: cached_stage,
            assets: cached_assets,
            engine: &mut entry.engine,
            motion: preloaded_motion.as_ref(),
        };

        let mut stdout = String::new();
        if let Export::Still { index, path } = export {
            let img = review.frame(index)?;
            drop(guard);
            ensure_parent_dir(path)?;
            save_png_fast(&img, path)?;
            write_done(&mut stdout, args.json, path, 1, t0)?;
            return Ok(stdout);
        }
        if !args.at.is_empty() {
            run_stage_stills(&mut review, args, &mut stdout)?;
        }
        if let Some(path) = mp4 {
            encode_stage_video(&mut review, args, base, dims, path, range, t0, &mut stdout)?;
        }
        drop(guard);
        Ok(stdout)
    }

    #[expect(
        clippy::too_many_arguments,
        reason = "internal helper splitting stage MP4 encode out of run_stage_in_daemon"
    )]
    fn encode_stage_video(
        review: &mut Review<'_>,
        args: &StageArgs,
        base: &Path,
        dims: (u32, u32),
        path: &Path,
        range: std::ops::Range<u32>,
        t0: Instant,
        stdout: &mut String,
    ) -> Result<(), CliError> {
        let total = range.len() as u32;
        let mut ff = spawn_ffmpeg(
            path,
            Video {
                dims,
                fps: review.stage.fps,
                encode: args.encode,
                yuv_input: true,
                audio: Mix {
                    bed: args.audio.as_deref(),
                    scene: Some(SceneAudio {
                        clips: &review.stage.audio,
                        base,
                        offset: f64::from(range.start) / f64::from(review.stage.fps),
                    }),
                },
            },
        )?;
        let mut progress = Progress {
            json: args.json,
            start: t0,
            total: Some(total),
            sink: Some(stdout),
        };
        review.encode(Film {
            ff: &mut ff,
            format: args.encode.yuv_format(),
            range,
            motion_path: args.motion.as_deref(),
            progress: &mut progress,
        })?;
        let status = ff.wait()?;
        if !status.success() {
            return Err(CliError::Usage(format!("ffmpeg exited with {status}")));
        }
        progress.finish(path, total);
        Ok(())
    }

    fn write_done(
        stdout: &mut String,
        json: bool,
        path: &Path,
        frames: u32,
        t0: Instant,
    ) -> Result<(), CliError> {
        let elapsed = t0.elapsed().as_secs_f32();
        if json {
            writeln!(
                stdout,
                "{}",
                serde_json::json!({
                    "event": "done",
                    "output": path,
                    "frames": frames,
                    "elapsed_sec": elapsed,
                })
            )
            .map_err(|e| CliError::Usage(e.to_string()))?;
        } else {
            writeln!(
                stdout,
                "rendered {frames} frames in {elapsed:.2}s -> {}",
                path.display()
            )
            .map_err(|e| CliError::Usage(e.to_string()))?;
        }
        Ok(())
    }

    fn run_stage_stills(
        review: &mut Review<'_>,
        args: &StageArgs,
        stdout: &mut String,
    ) -> Result<(), CliError> {
        let base = args.stage.parent().unwrap_or_else(|| Path::new("."));
        let dir = args
            .frames_dir
            .clone()
            .unwrap_or_else(|| base.join("review"));
        fs::create_dir_all(&dir)?;
        let mut meta: Vec<(PathBuf, u32)> = Vec::with_capacity(args.at.len());
        let mut frames: Vec<RgbaImage> = Vec::with_capacity(args.at.len());
        for &t in &args.at {
            if !t.is_finite() || t < 0.0 || t > review.stage.duration_sec {
                return Err(CliError::Usage(format!(
                    "review time {t} outside the stage"
                )));
            }
            let index =
                ((t * review.stage.fps as f32).round() as u32).min(review.stage.total_frames() - 1);
            frames.push(review.frame(index)?);
            meta.push((dir.join(format!("t{t}.png")), index));
        }
        let sheet_result: Option<(RgbaImage, u32)> =
            std::thread::scope(|s| -> Result<Option<(RgbaImage, u32)>, CliError> {
                let frames_slice = frames.as_slice();
                let sheet_handle = if let Some(path) = &args.contact_sheet {
                    let opts = resolve_sheet_options(
                        frames_slice.len(),
                        args.sheet_cols,
                        args.sheet_tile_width,
                        DEFAULT_SHEET_GAP_PX,
                        "--sheet-cols",
                    )?;
                    Some(s.spawn(move || -> Result<(RgbaImage, u32), CliError> {
                        let sheet = save_contact_sheet(frames_slice, path, opts)?;
                        Ok((sheet, opts.cols))
                    }))
                } else {
                    None
                };
                let mut handles = Vec::with_capacity(meta.len());
                for ((path, _), img) in meta.iter().zip(frames_slice.iter()) {
                    handles.push(s.spawn(move || save_png_fast(img, path)));
                }
                for handle in handles {
                    handle.join().map_err(|panic| {
                        CliError::Usage(format!("PNG save worker panicked: {panic:?}"))
                    })??;
                }
                sheet_handle
                    .map(|h| {
                        h.join().map_err(|panic| {
                            CliError::Usage(format!("contact sheet worker panicked: {panic:?}"))
                        })?
                    })
                    .transpose()
            })?;
        for (path, index) in &meta {
            if args.json {
                writeln!(
                    stdout,
                    "{}",
                    serde_json::json!({"event": "still", "output": path, "frame": index})
                )
                .map_err(|e| CliError::Usage(e.to_string()))?;
            } else {
                writeln!(stdout, "{}", path.display())
                    .map_err(|e| CliError::Usage(e.to_string()))?;
            }
        }
        if let (Some(path), Some((sheet, cols))) = (&args.contact_sheet, sheet_result) {
            if args.json {
                writeln!(
                    stdout,
                    "{}",
                    serde_json::json!({"event": "sheet", "output": path, "frames": meta.len()})
                )
                .map_err(|e| CliError::Usage(e.to_string()))?;
            } else {
                writeln!(
                    stdout,
                    "contact sheet {}x{} ({} frames, {} cols) -> {}",
                    sheet.width(),
                    sheet.height(),
                    meta.len(),
                    cols,
                    path.display()
                )
                .map_err(|e| CliError::Usage(e.to_string()))?;
            }
        }
        Ok(())
    }

    fn run_pipe_in_daemon(state: &DaemonState, args: &PipeArgs) -> Result<String, CliError> {
        if !(1..=240).contains(&args.fps) {
            return Err(CliError::Usage(format!(
                "invalid fps {} (must be between 1 and 240)",
                args.fps
            )));
        }
        let t0 = Instant::now();
        let is_png = args
            .out
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("png"));
        let OpenedPipe {
            frames: mut input_iter,
            dims,
            total: planned_total,
        } = open_pipe_input(args, is_png)?;
        let fps = args.fps as f32;
        let mut overlay_feed = args
            .overlay
            .as_deref()
            .map(|p| OverlayFeed::open(p, fps))
            .transpose()?;

        let config = PipeConfig {
            width: dims.0,
            height: dims.1,
            format: args.format,
            finish: args.finish,
            chromatic_aberration: args.chromatic_aberration,
        };
        let mut stdout = String::new();

        if is_png {
            let Some(frame_bytes) = input_iter.next_rgba()? else {
                return Err(CliError::Usage(
                    "no RGBA frames received by pipe".to_owned(),
                ));
            };
            let finished = {
                let mut guard = state
                    .gpu
                    .lock()
                    .map_err(|err| CliError::Usage(format!("GPU mutex poisoned: {err}")))?;
                let engine = guard.get_or_build_pipe(config, overlay_feed.is_some())?;
                if let Some(ov) = &mut overlay_feed
                    && let Some(frame) = ov.next_frame(0.0)?
                {
                    engine.update_overlay_rgba(frame.rgba, frame.dims)?;
                }
                let pixels = engine.render_rgba(0, &frame_bytes)?;
                drop(guard);
                pixels
            };
            ensure_parent_dir(&args.out)?;
            let img = RgbaImage::from_raw(dims.0, dims.1, finished)
                .ok_or_else(|| CliError::Usage("rendered RGBA buffer size mismatch".to_owned()))?;
            save_png_fast(&img, &args.out)?;
            if args.json {
                stdout.push_str(
                    &serde_json::json!({
                        "event": "still",
                        "out": args.out,
                        "width": dims.0,
                        "height": dims.1,
                        "elapsed_ms": t0.elapsed().as_millis(),
                    })
                    .to_string(),
                );
                stdout.push('\n');
            }
            return Ok(stdout);
        }

        run_pipe_video_in_daemon(
            state,
            args,
            config,
            input_iter,
            overlay_feed,
            dims,
            planned_total,
            t0,
            &mut stdout,
        )?;
        Ok(stdout)
    }

    #[expect(
        clippy::too_many_arguments,
        clippy::too_many_lines,
        reason = "orchestrates cached GPU pipe video encoding and optional QC in the daemon"
    )]
    fn run_pipe_video_in_daemon(
        state: &DaemonState,
        args: &PipeArgs,
        config: PipeConfig,
        mut input_iter: crate::PipeFrameIter,
        mut overlay_feed: Option<OverlayFeed>,
        dims: (u32, u32),
        planned_total: Option<u32>,
        t0: Instant,
        stdout: &mut String,
    ) -> Result<(), CliError> {
        let fps = args.fps as f32;
        let can_pack_yuv =
            dims.0 >= 32 && dims.1 >= 32 && dims.0.is_multiple_of(8) && dims.1.is_multiple_of(2);
        let yuv_fmt = args.encode.yuv_format();
        let mut ff = spawn_ffmpeg(
            &args.out,
            Video {
                dims,
                fps: args.fps,
                encode: args.encode,
                yuv_input: can_pack_yuv,
                audio: Mix {
                    bed: args.audio.as_deref(),
                    scene: None,
                },
            },
        )?;
        let mut progress = Progress {
            json: args.json,
            start: t0,
            total: planned_total,
            sink: Some(stdout),
        };
        let mut frame_count = 0_u32;
        {
            let mut guard = state
                .gpu
                .lock()
                .map_err(|err| CliError::Usage(format!("GPU mutex poisoned: {err}")))?;
            let engine = guard.get_or_build_pipe(config, overlay_feed.is_some())?;
            if engine.can_pack_yuv() && can_pack_yuv {
                let mut read_err: Option<CliError> = None;
                let file_items = std::iter::from_fn(|| match input_iter.next_rgba() {
                    Ok(Some(rgba)) => {
                        let idx = frame_count;
                        frame_count += 1;
                        Some((idx, rgba))
                    }
                    Ok(None) => None,
                    Err(err) => {
                        read_err = Some(err);
                        None
                    }
                });
                crate::pipe_yuv(&mut ff, dims, &mut progress, |on_frame| {
                    engine.render_stream_yuv_with(
                        file_items,
                        yuv_fmt,
                        |updater, (idx, frame_bytes)| {
                            updater.upload_frame(frame_bytes)?;
                            if let Some(ov) = &mut overlay_feed
                                && let Some(frame) =
                                    ov.next_frame(*idx as f32 / fps).map_err(|e| {
                                        understudy_build_lens::LensError::TextureUpdate(
                                            e.to_string(),
                                        )
                                    })?
                            {
                                updater.update_overlay_rgba(frame.rgba, frame.dims)?;
                            }
                            Ok(*idx)
                        },
                        on_frame,
                    )
                })?;
                if let Some(err) = read_err {
                    drop(guard);
                    drop(ff.kill());
                    drop(ff.wait());
                    return Err(err);
                }
            } else {
                let mut rgb_scratch = Vec::with_capacity((dims.0 * dims.1 * 3) as usize);
                let ff_stdin = ff
                    .stdin
                    .take()
                    .ok_or_else(|| CliError::Usage("ffmpeg stdin pipe unavailable".to_owned()))?;
                let mut writer = io::BufWriter::new(ff_stdin);
                while let Some(rgba) = input_iter.next_rgba()? {
                    let idx = frame_count;
                    frame_count += 1;
                    if let Some(ov) = &mut overlay_feed
                        && let Some(frame) = ov.next_frame(idx as f32 / fps)?
                    {
                        engine.update_overlay_rgba(frame.rgba, frame.dims)?;
                    }
                    let finished = engine.render_rgba(idx, &rgba)?;
                    understudy_build_lens::write_rgb24(&finished, &mut rgb_scratch, &mut writer)?;
                    progress.update(idx, frame_count);
                }
                writer.flush()?;
            }
        }
        if frame_count == 0 {
            drop(ff.kill());
            drop(ff.wait());
            return Err(CliError::Usage(
                "no RGBA frames received by pipe".to_owned(),
            ));
        }
        if let Some(expected) = args.expected_frames
            && frame_count != expected
        {
            drop(ff.kill());
            drop(ff.wait());
            return Err(CliError::Usage(format!(
                "pipe received {frame_count} frames, expected {expected}"
            )));
        }
        let status = ff.wait()?;
        if !status.success() {
            return Err(CliError::Usage(format!("ffmpeg exited with {status}")));
        }
        if let Some(web_path) = &args.web_out {
            transcode_web_mp4(&args.out, web_path)?;
        }
        if args.qc {
            let cfg = VideoQcConfig {
                expected_frames: Some(frame_count),
                expected_fps: Some(args.fps),
                ..VideoQcConfig::default()
            };
            let report = verify_video(&args.out, &cfg)?;
            format_qc(&report, args.json, stdout)?;
        }
        write_done(stdout, args.json, &args.out, frame_count, t0)?;
        Ok(())
    }

    fn format_qc(
        report: &understudy_build_qc::VideoQcReport,
        json: bool,
        stdout: &mut String,
    ) -> Result<(), CliError> {
        if json {
            stdout.push_str(&serde_json::json!({"event": "qc", "report": report}).to_string());
        } else {
            stdout.push_str(&serde_json::to_string_pretty(report)?);
        }
        stdout.push('\n');
        if !report.passed {
            return Err(CliError::Usage(format!(
                "QC failed: {}",
                report.failures.join("; ")
            )));
        }
        Ok(())
    }

    fn run_sheet_in_daemon(
        images: &[PathBuf],
        out: &Path,
        cols: Option<u32>,
        tile_width: u32,
        gap: u32,
    ) -> Result<String, CliError> {
        if images.is_empty() {
            return Err(CliError::Usage(
                "pass at least one input image for studio sheet".to_owned(),
            ));
        }
        let options = resolve_sheet_options(images.len(), cols, tile_width, gap, "--cols")?;
        let t0 = Instant::now();
        let frames = decode_images_parallel(images)?;
        let sheet = save_contact_sheet(&frames, out, options)?;
        Ok(format!(
            "contact sheet {}x{} ({} images, {} cols) in {:.2}s -> {}\n",
            sheet.width(),
            sheet.height(),
            frames.len(),
            options.cols,
            t0.elapsed().as_secs_f32(),
            out.display()
        ))
    }

    #[expect(
        clippy::too_many_lines,
        reason = "mirrors top-level CLI subcommand dispatch for warm daemon execution"
    )]
    fn dispatch_run(
        state: &DaemonState,
        cwd: &Path,
        args: &[String],
        studio_cache: Option<&str>,
        from_worker: bool,
    ) -> WireResponse {
        let json_flag = args
            .iter()
            .take_while(|a| a.as_str() != "--")
            .any(|a| a == "--json");
        let parsed = match Cli::try_parse_from(
            std::iter::once("studio").chain(args.iter().map(String::as_str)),
        ) {
            Ok(cli) => cli,
            Err(e) => {
                if json_flag && e.use_stderr() {
                    let msg = serde_json::json!({
                        "version": 1,
                        "event": "error",
                        "code": "arguments",
                        "message": e.to_string(),
                    });
                    return WireResponse::err(String::new(), format!("{msg}\n"));
                }
                return WireResponse::fallback();
            }
        };

        let result: Result<WireResponse, CliError> = match parsed.command {
            Commands::Project(project::Task::Mcp { .. }) => Ok(WireResponse::fallback()),
            Commands::Project(task) if !from_worker => serde_json::to_value(task)
                .map_err(CliError::from)
                .and_then(|val| state.run_worker(&val, cwd, studio_cache)),
            Commands::Inspect { path, json, edits } => {
                let resolved = resolve_in(cwd, path.clone());
                if edits.requested() || project::authored(&resolved) || project::is_film(&resolved)
                {
                    if from_worker {
                        return WireResponse::fallback();
                    }
                    let req = serde_json::json!({
                        "action": "inspect",
                        "path": path,
                        "json": json,
                        "args": edits,
                    });
                    state.run_worker(&req, cwd, studio_cache)
                } else {
                    inspect::inspect_non_film(&path, Some(cwd), json)
                        .map(|out| WireResponse::ok(out, String::new()))
                }
            }
            Commands::Explain(mut explain_args) => {
                explain_args.path = resolve_in(cwd, explain_args.path);
                explain_args.motion = resolve_opt(cwd, explain_args.motion);
                if project::is_film(&explain_args.path) {
                    if from_worker {
                        return WireResponse::fallback();
                    }
                    let req = serde_json::json!({"action": "explain", "args": explain_args});
                    state.run_worker(&req, cwd, studio_cache)
                } else {
                    vision::explain_to_string(explain_args)
                        .map(|out| WireResponse::ok(format!("{out}\n"), String::new()))
                }
            }
            Commands::Review(mut review_args) => {
                let display_out = review_args
                    .out
                    .clone()
                    .unwrap_or_else(|| review_args.path.with_file_name("review").join("sheet.png"));
                let orig_path = review_args.path.clone();
                let orig_motion = review_args.motion.clone();
                let orig_out = review_args.out.clone();
                review_args.path = resolve_in(cwd, review_args.path);
                review_args.motion = resolve_opt(cwd, review_args.motion);
                review_args.out = resolve_opt(cwd, review_args.out);
                if project::is_film(&review_args.path) {
                    if from_worker {
                        return WireResponse::fallback();
                    }
                    review_args.path = orig_path;
                    review_args.motion = orig_motion;
                    review_args.out = orig_out;
                    let req = serde_json::json!({"action": "review", "args": review_args});
                    state.run_worker(&req, cwd, studio_cache)
                } else {
                    let is_json = review_args.json;
                    match vision::review_to_string(
                        review_args,
                        Some(&display_out),
                        |stage_path, stage, assets, scale, render| {
                            let stage_bytes = fs::read(stage_path)?;
                            let base = stage_path.parent().unwrap_or_else(|| Path::new("."));
                            let svg_scale = (2.0 * scale).max(1.0);
                            let key = stage_cache_key(
                                &stage_bytes,
                                stage,
                                base,
                                scale,
                                svg_scale,
                                vision::REVIEW_FINISH,
                            );
                            let mut guard = state.gpu.lock().map_err(|err| {
                                CliError::Usage(format!("GPU mutex poisoned: {err}"))
                            })?;
                            let render_res = if (scale - 1.0).abs() < f32::EPSILON {
                                let engine =
                                    guard.get_or_build_review_engine(key, stage, assets)?;
                                render(stage, assets, engine)
                            } else {
                                let mut scaled = stage.clone();
                                scaled.scale(scale);
                                let entry = guard.get_or_build_stage(
                                    key,
                                    scaled,
                                    base,
                                    svg_scale,
                                    vision::REVIEW_FINISH,
                                )?;
                                let Some((cached_stage, cached_assets)) = entry.prepared.as_ref()
                                else {
                                    return Err(CliError::Usage(
                                        "cached review stage missing assets".to_owned(),
                                    ));
                                };
                                render(cached_stage, cached_assets, &mut entry.engine)
                            };
                            drop(guard);
                            render_res
                        },
                    ) {
                        Ok((out, None)) => Ok(WireResponse::ok(out, String::new())),
                        Ok((out, Some(msg))) => {
                            let err = CliError::Usage(msg);
                            let mut resp = format_cli_error(&err, is_json);
                            resp.stdout = out;
                            Ok(resp)
                        }
                        Err(e) => Err(e),
                    }
                }
            }
            Commands::Render(mut render_args) => {
                render_args.shots = resolve_in(cwd, render_args.shots);
                if project::is_film(&render_args.shots) && !from_worker {
                    render_project_request(&render_args)
                        .and_then(|req| state.run_worker(&req, cwd, studio_cache))
                } else {
                    Ok(WireResponse::fallback())
                }
            }
            Commands::Stage {
                watch,
                json,
                selection,
                stage,
                at,
                frames_dir,
                contact_sheet,
                sheet_cols,
                sheet_tile_width,
                out,
                audio,
                motion,
                overlay,
                scale,
                svg_scale,
                grain,
                vignette,
                tone,
                encoder,
                preset,
                crf,
            } => {
                if watch || motion.as_deref().is_some_and(|p| p.as_os_str() == "-") {
                    Ok(WireResponse::fallback())
                } else {
                    let stage_args = StageArgs {
                        watch: false,
                        json,
                        selection,
                        stage: resolve_in(cwd, stage),
                        at,
                        frames_dir: resolve_opt(cwd, frames_dir),
                        contact_sheet: resolve_opt(cwd, contact_sheet),
                        sheet_cols,
                        sheet_tile_width,
                        out: resolve_opt(cwd, out),
                        audio: resolve_opt(cwd, audio),
                        motion: resolve_opt(cwd, motion),
                        overlay: resolve_opt(cwd, overlay),
                        scale,
                        svg_scale,
                        finish: Finish {
                            grain_strength: grain,
                            halation: 0.0,
                            vignette,
                            tone: match tone {
                                CliTone::Neutral => Tone::Neutral,
                                CliTone::Film => Tone::Film,
                            },
                        },
                        encode: Encode {
                            encoder,
                            preset,
                            crf,
                        },
                    };
                    run_stage_in_daemon(state, &stage_args)
                        .map(|stdout| WireResponse::ok(stdout, String::new()))
                }
            }
            Commands::Pipe {
                json,
                input,
                input_raw,
                width,
                height,
                fps,
                pixel_format,
                dof,
                overlay,
                audio,
                out,
                web_out,
                grain,
                vignette,
                halation,
                chromatic_aberration,
                tone,
                encoder,
                preset,
                crf,
                expected_frames,
                qc,
            } => {
                if input_raw.is_none() && input.as_deref().is_none_or(|p| p.as_os_str() == "-") {
                    Ok(WireResponse::fallback())
                } else {
                    let pipe_format = match (pixel_format, dof) {
                        (CliPixelFormat::Rgba8, false) => Ok(PipeFormat::Rgba8Srgb),
                        (CliPixelFormat::Rgba8, true) => Err(CliError::Usage(
                            "--dof requires --pixel-format rgba16f so signed CoC can travel in alpha"
                                .to_owned(),
                        )),
                        (CliPixelFormat::Rgba16f, depth_of_field) => {
                            Ok(PipeFormat::Rgba16Float { depth_of_field })
                        }
                    };
                    pipe_format.and_then(|format| {
                        let pipe_args = PipeArgs {
                            json,
                            input: resolve_opt(cwd, input),
                            input_raw: resolve_opt(cwd, input_raw),
                            width,
                            height,
                            fps,
                            format,
                            overlay: resolve_opt(cwd, overlay),
                            audio: resolve_opt(cwd, audio),
                            out: resolve_in(cwd, out),
                            web_out: resolve_opt(cwd, web_out),
                            finish: Finish {
                                grain_strength: grain,
                                halation,
                                vignette,
                                tone: match tone {
                                    CliTone::Neutral => Tone::Neutral,
                                    CliTone::Film => Tone::Film,
                                },
                            },
                            chromatic_aberration,
                            encode: Encode {
                                encoder,
                                preset,
                                crf,
                            },
                            expected_frames,
                            qc,
                        };
                        run_pipe_in_daemon(state, &pipe_args)
                            .map(|stdout| WireResponse::ok(stdout, String::new()))
                    })
                }
            }
            Commands::Sheet {
                images,
                out,
                cols,
                tile_width,
                gap,
            } => {
                let resolved_images: Vec<PathBuf> =
                    images.into_iter().map(|p| resolve_in(cwd, p)).collect();
                let resolved_out = resolve_in(cwd, out);
                run_sheet_in_daemon(&resolved_images, &resolved_out, cols, tile_width, gap)
                    .map(|stdout| WireResponse::ok(stdout, String::new()))
            }
            Commands::Qc(qc_args) => {
                let video = resolve_in(cwd, qc_args.video);
                let contact_sheet = resolve_opt(cwd, qc_args.contact_sheet);
                if let Some(film) = qc_args.film {
                    if from_worker {
                        return WireResponse::fallback();
                    }
                    let req = serde_json::json!({
                        "action": "qc",
                        "path": resolve_in(cwd, film),
                        "video": video,
                        "contact_sheet": contact_sheet,
                        "json": qc_args.json,
                    });
                    state.run_worker(&req, cwd, studio_cache)
                } else {
                    run_qc_in_daemon(
                        &video,
                        resolve_opt(cwd, qc_args.shots).as_deref(),
                        resolve_opt(cwd, qc_args.stage).as_deref(),
                        qc_args.expected_frames,
                        qc_args.expected_fps,
                        contact_sheet,
                        qc_args.json,
                    )
                }
            }
            Commands::Project(_)
            | Commands::Capabilities { .. }
            | Commands::Doctor { .. }
            | Commands::Init { .. }
            | Commands::Skill
            | Commands::Devices
            | Commands::Frame { .. }
            | Commands::Stitch { .. }
            | Commands::Validate { .. }
            | Commands::Photo { .. }
            | Commands::Preview { .. }
            | Commands::Daemon { .. }
            | Commands::InternalDaemon => Ok(WireResponse::fallback()),
        };

        match result {
            Ok(resp) => resp,
            Err(err) => format_cli_error(&err, json_flag),
        }
    }

    fn run_qc_in_daemon(
        video: &Path,
        shots: Option<&Path>,
        stage: Option<&Path>,
        expected_frames: Option<u32>,
        expected_fps: Option<u32>,
        contact_sheet: Option<PathBuf>,
        json: bool,
    ) -> Result<WireResponse, CliError> {
        let mut cfg = VideoQcConfig {
            expected_frames,
            expected_fps,
            contact_sheet_out: contact_sheet,
            ..Default::default()
        };
        if let Some(sp) = shots {
            let tl = load_timeline(sp)?;
            cfg.expected_frames = Some(tl.total_frames());
            cfg.expected_fps = Some(tl.spec().fps);
            cfg.planned_cuts = tl.cut_frames().to_vec();
        } else if let Some(st_path) = stage {
            let st = Stage::load(st_path)?;
            cfg.expected_frames = Some(st.total_frames());
            cfg.expected_fps = Some(st.fps);
            cfg.planned_cuts = st.cuts;
        }
        let report = verify_video(video, &cfg)?;
        let mut stdout = String::new();
        match format_qc(&report, json, &mut stdout) {
            Ok(()) => Ok(WireResponse::ok(stdout, String::new())),
            Err(err) => {
                let mut resp = format_cli_error(&err, json);
                resp.stdout = stdout;
                Ok(resp)
            }
        }
    }

    fn handle_connection(mut stream: UnixStream, state: &DaemonState) {
        let mut line = String::new();
        let read_ok = {
            let mut reader = BufReader::new(&stream);
            reader.read_line(&mut line).is_ok()
        };
        if !read_ok || line.trim().is_empty() {
            return;
        }
        state.active.fetch_add(1, Ordering::AcqRel);
        state.touch();

        let mut should_wake_listener = false;
        let response = match serde_json::from_str::<WireRequest>(&line) {
            Ok(WireRequest::Status) => {
                let (gpu_warm, stages, pipes) = state.gpu.lock().map_or((false, 0, 0), |g| {
                    (g.gpu.is_some(), g.stages.len(), g.pipes.len())
                });
                let worker_warm = state.worker.lock().is_ok_and(|w| w.is_some());
                let payload = serde_json::json!({
                    "running": true,
                    "pid": std::process::id(),
                    "uptime_ms": state.started_at.elapsed().as_millis(),
                    "gpu_warm": gpu_warm,
                    "worker_warm": worker_warm,
                    "cached_stages": stages,
                    "cached_pipes": pipes,
                });
                WireResponse::ok(format!("{payload}\n"), String::new())
            }
            Ok(WireRequest::Shutdown) => {
                state.shutdown.store(true, Ordering::Release);
                should_wake_listener = true;
                WireResponse::ok("stopped\n".to_owned(), String::new())
            }
            Ok(WireRequest::Run {
                cwd,
                args,
                studio_cache,
                from_worker,
            }) => dispatch_run(state, &cwd, &args, studio_cache.as_deref(), from_worker),
            Err(_) => serde_json::from_str::<WorkerCallback>(&line).map_or_else(
                |_| WireResponse::err(String::new(), "error: invalid daemon request\n".to_owned()),
                |cb| {
                    dispatch_run(
                        state,
                        &cb.cwd,
                        &cb.args,
                        cb.studio_cache.as_deref(),
                        cb.from_worker,
                    )
                },
            ),
        };

        state.touch();
        state.active.fetch_sub(1, Ordering::AcqRel);

        if let Ok(mut out) = serde_json::to_vec(&response) {
            out.push(b'\n');
            drop(stream.write_all(&out));
            drop(stream.flush());
        }
        drop(stream);
        if should_wake_listener {
            drop(UnixStream::connect(&state.sock_path));
        }
    }

    pub(crate) fn serve() -> Result<(), CliError> {
        let (exe_path, _) = executable_fingerprint()?;
        let sock_path = socket_path()?;
        if sock_path.exists() {
            if send_wire(&sock_path, &WireRequest::Status).is_ok() {
                return Ok(());
            }
            drop(fs::remove_file(&sock_path));
        }
        if let Some(parent) = sock_path.parent()
            && !parent.exists()
        {
            let mut builder = fs::DirBuilder::new();
            builder.mode(0o700);
            builder.recursive(true);
            builder.create(parent)?;
        }
        let listener = match UnixListener::bind(&sock_path) {
            Ok(l) => l,
            Err(err) if err.kind() == io::ErrorKind::AddrInUse => {
                if send_wire(&sock_path, &WireRequest::Status).is_ok() {
                    return Ok(());
                }
                drop(fs::remove_file(&sock_path));
                UnixListener::bind(&sock_path)?
            }
            Err(err) => return Err(err.into()),
        };

        let runtime_dir =
            std::env::temp_dir().join(format!("studio-daemon-rt-{}", std::process::id()));
        let mut dir_builder = fs::DirBuilder::new();
        dir_builder.mode(0o700);
        dir_builder.recursive(true);
        dir_builder.create(&runtime_dir)?;
        project::extract_runtime(&runtime_dir)?;

        let idle_sec = std::env::var("STUDIO_DAEMON_IDLE_SEC")
            .ok()
            .and_then(|v| v.parse::<u64>().ok())
            .unwrap_or(DEFAULT_IDLE_SEC);

        let state = Arc::new(DaemonState {
            gpu: Mutex::new(GpuCache::default()),
            worker: Mutex::new(None),
            active: AtomicUsize::new(0),
            last_activity_ms: AtomicU64::new(0),
            shutdown: AtomicBool::new(false),
            started_at: Instant::now(),
            sock_path: sock_path.clone(),
            runtime_dir: runtime_dir.clone(),
            exe_path,
        });

        // Pre-warm GPU device asynchronously on startup so the very first GPU request hits warm Metal.
        let prewarm = Arc::clone(&state);
        std::thread::spawn(move || {
            if let Ok(mut guard) = prewarm.gpu.lock() {
                drop(guard.gpu());
            }
        });

        let watchdog = Arc::clone(&state);
        std::thread::spawn(move || {
            let idle_ms = idle_sec.saturating_mul(1000);
            while !watchdog.shutdown.load(Ordering::Acquire) {
                std::thread::sleep(Duration::from_secs(2));
                if watchdog.shutdown.load(Ordering::Acquire) {
                    break;
                }
                let active = watchdog.active.load(Ordering::Acquire);
                let now_ms = watchdog.started_at.elapsed().as_millis() as u64;
                let last_ms = watchdog.last_activity_ms.load(Ordering::Relaxed);
                if active == 0 && now_ms.saturating_sub(last_ms) >= idle_ms {
                    watchdog.shutdown.store(true, Ordering::Release);
                    drop(send_wire(&watchdog.sock_path, &WireRequest::Shutdown));
                    break;
                }
            }
        });

        for incoming in listener.incoming() {
            if state.shutdown.load(Ordering::Acquire) {
                break;
            }
            let Ok(stream) = incoming else {
                if state.shutdown.load(Ordering::Acquire) {
                    break;
                }
                continue;
            };
            let st = Arc::clone(&state);
            std::thread::spawn(move || {
                handle_connection(stream, &st);
            });
        }

        // Wait briefly for in-flight connections to finish before cleaning up.
        let drain_deadline = Instant::now() + Duration::from_secs(2);
        while state.active.load(Ordering::Acquire) > 0 && Instant::now() < drain_deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        if let Ok(mut guard) = state.worker.lock()
            && let Some(mut worker) = guard.take()
        {
            worker.shutdown();
        }
        drop(fs::remove_file(&sock_path));
        drop(fs::remove_dir_all(&runtime_dir));
        Ok(())
    }
}

#[cfg(unix)]
pub(super) use unix_impl::{cmd_daemon, serve, try_dispatch};
