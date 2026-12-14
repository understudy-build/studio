# Measure a Studio edit

For a single cue, run `studio export film.ts --mark press -o press.png`. For motion around it, use `--from` and `--to`. Studio can render a frame or an interval without building a complete movie first. After a camera edit, a movie export reuses the soundtrack. After a mix edit, it reuses unchanged scene encodes.

## Compare two builds

Keep a copy of the release binary before editing. Both binaries embed their own project runtime. From the repository root, build again and run the [benchmark](../examples/benchmark.mjs) with Node 24+, FFmpeg and ffprobe.

```sh
cargo build --locked --release --bin studio
cp target/release/studio target/studio-before

# After the change
cargo build --locked --release --bin studio
node examples/benchmark.mjs target/studio-before target/release/studio \
  --retime send.press=3.5 --dial
```

The default project is [technical.ts](../author/technical.ts). Pass `--film path/to/film.ts --from 90` to measure a 16-frame interval starting at frame 90 and a still at 98. Choose a film that passes strict review and QC. Use `--retime scene.mark=seconds` for a comparison grid and `--dial` for the [OBJ example](../author/dial.ts). Only run trusted scripts.

The benchmark alternates the order of the binaries. Each command family starts with an empty Studio cache in a temporary directory. Repeated commands share that cache. The operating system's file cache stays warm. Each JSON line contains the wall times and medians in milliseconds. Use `--runs 1` for a quick check and leave the machine idle for comparisons.

After timing, the script decodes the files and compares SHA-256 hashes of the full export and draft streams, stills, and sheets. It compares excerpt audio separately because older versions compressed the excerpt picture twice. [Film tests](../tests/film.test.mjs) check the actual decoded frame count, picture changes and audio timing across a cut.

## Understudy

The test film has two scenes, 1,283 frames at 1920 × 1080 and 60 fps, with a normalized music bed and effects. The run used an Apple M1 Max with Metal, Node 24.18.1 and FFmpeg 8.1.2. The baseline was the tree at `cbc61b1`. The table shows medians of three alternating runs. Movie exports used VideoToolbox and drafts used x264.

```sh
node examples/benchmark.mjs target/studio-before target/release/studio \
  --film "$HOME/Movies/Studio-examples/v1/Understudy/film.ts" \
  --encoder videotoolbox --from 562 --retime discover.press=10 --dial
```

| Task | Before (ms) | After (ms) |
| --- | ---: | ---: |
| Inspect | 122 | 119 |
| Explain frame 570 | 294 | 252 |
| Review report | 403 | 270 |
| Review sheet | 716 | 471 |
| First still | 342 | 349 |
| Repeat still | 347 | 128 |
| Retime comparison | 1,188 | 797 |
| Repeat comparison | 1,189 | 192 |
| 16-frame excerpt | 3,924 | 905 |
| First export | 5,427 | 4,453 |
| Repeat export | 1,323 | 280 |
| Repeat strict export | 3,407 | 1,625 |
| QC and contact sheet | 2,910 | 1,388 |
| First draft | 2,746 | 1,978 |
| Repeat draft | 1,237 | 223 |
| 3D dial still | 13,724 | 385 |

The first ordinary still took 7 ms longer in the median. On a repeat request the verified PNG saved 219 ms. The 3D still saved more time on the first request because it needed one angle from a 120-frame turntable.

All three rounds produced identical decoded video and audio for the full movie and the draft. The review and QC sheets, comparison grids, stills and excerpt audio matched too. The 16-frame excerpt matched the video from a direct native render of frames 562 through 577. The old film export added a second compression pass after trimming.

A separate check rendered seven intervals across three colored shots in draft and export modes with both encoders. All 28 outputs decoded to the expected frame count and color sequence. A mix of short and long H.264 shots can change how far decoding runs ahead of presentation. Studio now keeps a continuous decode clock through those joins.

## Warm daemon

On Unix platforms, `studio` transparently auto-spawns a per-binary background daemon so repeated interactive commands avoid cold GPU initialization, shader compilation, system font scanning, and Node 24 startup:

```sh
studio daemon status --json
studio daemon stop
STUDIO_NO_DAEMON=1 studio export film.ts --frame 10 -o still.png
```

- Each executable binary gets its own Unix socket hashed from canonical path, mtime, and length. Rebuilding `studio` starts a fresh daemon automatically.
- The daemon pre-warms one `GpuContext`, keeps bounded LRU caches of compiled `StageEngine` (up to 4, invalidated whenever stage JSON or referenced asset/WGSL `(mtime, len)` changes) and `PipeEngine` (up to 4) pipelines, and keeps one Node 24 worker alive with per-request ESM cache-busting and `(mtime, size)`-memoized `ffprobe`.
- Set `STUDIO_NO_DAEMON=1` to bypass the daemon. Set `STUDIO_DAEMON_IDLE_SEC` (default `120`) to change the idle shutdown timeout. Streaming commands (`--watch`, `mcp`, `--motion -`, stdin `pipe`) always run directly in the foreground process.

Medians at 1920 × 1080 on Apple Silicon (Metal, Node 24, release build, 3 cold vs 5 warm runs):

| Operation | Cold (`STUDIO_NO_DAEMON=1`) | Warm (daemon) |
| --- | ---: | ---: |
| `inspect film.ts` | 101.0 ms | 6.6 ms |
| `explain film.ts` | 101.0 ms | 7.0 ms |
| `review film.ts --report-only` | 105.7 ms | 10.2 ms |
| `review stage` (1080p sheet) | 73.1 ms | 29.5 ms |
| `review film.ts` (1080p sheet) | 151.4 ms | 35.4 ms |
| `stage --frame 10` (1080p WGSL) | 41.4 ms | 18.4 ms |
| `stage --at 4x + contact sheet` | 75.6 ms | 35.7 ms |
| `export film.ts --frame 10` | 110.1 ms | 13.1 ms |
| `pipe --input-raw` (`rgba16f` + DoF still) | 37.0 ms | 12.5 ms |
| `export` cached MP4 | 163.3 ms | 9.7 ms |
| `diff film.ts --retime` | 104.9 ms | 6.8 ms |

## Where the time goes

- The warm daemon holds the GPU device, compiled `StageEngine`/`PipeEngine` pipelines, and Node 24 worker across invocations; system fonts load once per process into a shared `fontdb` instead of rescanning on every SVG or review caption.
- `PostChain` compiles downsample, half-resolution DoF, and RGBA finish pipelines lazily only when a frame uses them. Pure-shader stages with no surfaces or overlays skip raster pipelines and intermediate targets entirely, and stateful compute substeps batch into one compute pass while resuming forward jumps without replaying from frame 0.
- `studio review` runs all geometry and text diagnostics at full stage resolution, then renders contact-sheet tiles directly at native tile size (up to 480 × 608) while rasterizing captions and compositing tiles in parallel. `stage --at --contact-sheet` writes individual PNGs and builds the sheet concurrently.
- Single full-frame external producer scenes stream straight into `studio pipe` via fd-to-fd handoff (or directly into the warm `PipeEngine` via `--input-raw` for stills), avoiding intermediate encode/decode round-trips.
- A range keeps the scene clock. The renderer draws only the requested picture interval. The mixer keeps enough context for fades, ducking and normalization, then cuts the mastered track at sample boundaries. A short cold excerpt can still spend most of its time on sound.
- The GPU skips depth-of-field work on sharp frames. A static surface can stay on screen as a cursor moves over it. In five paired runs on the 4K demo, drawing and delivering 120 frames to a byte sink took 365 ms, down from 465 ms. Including x264 ultrafast, the median moved from 899 to 873 ms. Encoder time limits the improvement on that workload.
- At 3840 × 2160, a single-channel blur target saves 47.5 MiB. Allocating only the requested output buffers avoids another 59.3 MiB for stills or 63.3 MiB for movies. These figures describe GPU resource sizes. They exclude driver overhead and other allocations.
- The OBJ renderer shades flat faces once, skips pixels outside a triangle's scanline span and hands off complete frames in order from up to four workers. A still renders just its angle. All 120 decoded RGBA frames of the dial matched the original.
- For video textures, FFmpeg selects review samples after frame-rate conversion and before RGBA transfer. Source trims and nonzero timestamps keep the sequential path to preserve frame alignment. A six-sample review of a 1080p video texture took 585 ms, down from 1,465 ms, with identical PNG and JSON output.
- QC reads mean luma and the difference from the preceding frame in one pass. If the container declares its frame count, the contact sheet shares that decode. Strict exports always inspect the selected scenes and check the encoded output.

Cache entries use space until you remove them. Studio verifies the cached bytes on reuse. Hashing large video files and image sequences still costs I/O. See [film exports](films.md#render-and-share) for cache placement and [JSON events](films.md#automate-the-edit) for cache status.
