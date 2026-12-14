# studio

Direct and render films locally from TypeScript or JSON. Give an agent a scene and a cue to edit, inspect the projected frame and its sound, then render the cut. Studio also makes optical photographs and 2D hardware frames.

## Install

Requires Rust (edition 2024), a Metal, Vulkan, or DX12 GPU (`wgpu`), and `ffmpeg` + `ffprobe` on `PATH` for `render` and `qc`.

```bash
git clone https://github.com/understudy-build/studio.git
cd studio
cargo build --release --bin studio
```

The compiled binary is `./target/release/studio`. Run `cargo install --path crates/cli` to place `studio` on your `PATH`.

## Direct a film

Film projects use Node.js 24+ with no npm dependencies. Put FFmpeg with libx264, AAC and FFV1, plus ffprobe, on your path. Studio executes the module when you pass a script, including during inspection. Use scripts you trust.

```sh
studio doctor --json
studio init film
cd film
studio inspect technical.ts --json
studio review technical.ts --strict -o review.png
studio explain technical.ts --mark press --json
studio diff technical.ts --retime send.press=3.5 -o change.png
studio export technical.ts --retime send.press=3.5 --strict -o send.mp4
```

The timing edit moves the press, approach, sound and receipt together. It applies to that command. Keep the edit in the script or freeze it with `studio pack technical.ts --retime send.press=3.5 -o later`. Preview a different layout with `studio draft kinetic.ts --aspect portrait -o type.mp4` or render the product turntable with `studio export dial.ts --strict -o gain.mp4`.

Read [the agent workflow](docs/films.md) for revisions, exports, MCP and portable projects. Run `studio skill` for the short guide and `studio capabilities --json` for the installed command list.

- [Direct scenes and compose shots](docs/director.md) with subjects, camera moves, marks, responsive layouts and captions.
- [Run custom WGSL shaders and external engines](docs/engines.md) with stateful compute, external frame producers, and linear HDR + DoF streaming.
- [Import captures or footage](docs/ingest.md) with optional browser regions in CSS pixels.
- [Measure render and review times](docs/performance.md) on your own film, including cold and repeated exports.
- [Review a cut and investigate a frame](docs/vision.md) using projected geometry and event diagnostics.
- [Edit footage and mix sound](docs/media.md) with a narrated eclipse and a short coastal film. Run `sh examples/stories.sh` from the repository root to generate both.

## Start with a working stage

```bash
studio init film
cd film
studio inspect stage.json --json
studio stage stage.json --frame 84 -o still.png
studio stage stage.json --from 60 --to 105 -o click.mp4
studio stage stage.json -o film.mp4
studio qc film.mp4 --stage stage.json
```

The [starter](examples/demo/stage.json) includes a sample inbox, camera move and cursor click. Replace `inbox.svg` with your own screenshot or recording and adjust the surface size to its aspect ratio. Paths in the stage resolve relative to the JSON file. `init` keeps existing files and supplies editor schemas for stages and shot lists. Use `studio skill` to print the authoring guide for a coding agent.

### Review a frame while editing

```bash
studio stage stage.json --watch --frame 84 -o live.png
```

The terminal shows a scaled preview. Enter a zero-based frame number, a percentage such as `75%`, or `+` / `-` to step. Press Enter after each command. Enter `q` to quit. The full PNG updates in place, by default at `review/live.png`. Watch mode reads commands from stdin, so pass motion as a file.

Saving the stage, a referenced texture, font, overlay or motion file refreshes the current frame. The GPU stays open. Camera edits reuse prepared images. An invalid edit leaves the previous PNG in place. Shortening a film moves the playhead to the last frame if needed. Video stills decode through the requested frame to match the export's frame rate and end hold. For fast seeking in a long recording, use a numbered image sequence.

Both `stage` and `render` accept `--frame N -o still.png` or the half-open range `--from N --to M`. Omit either bound to use the beginning or end. The excerpt keeps the original motion, media and audio timing. For `--at` review, Studio rounds seconds to the nearest frame and treats the exact end time as the last frame. Check an excerpt with `studio qc click.mp4 --expected-frames 45 --expected-fps 30`.

### Author motion in TypeScript

The optional [authoring helpers](author/studio.ts) build ordinary stage JSON. Run the scripts from the generated project with Node 24. These two scripts write JSON to stdout. Pass the JSON to the native stage renderer.

```bash
node showcase.ts > showcase.json
studio stage showcase.json --at 0.4,1.6,3 --contact-sheet showcase.png
node gallery.ts > gallery.json
studio stage gallery.json -o gallery.mp4
```

```ts
import {defineFilm, spring} from './studio.ts'

const film = defineFilm({duration: 4, fps: 30, width: 1280, height: 720})
film.screen('inbox.svg', {corner_radius: 0.1})
film.camera.distance = film.track([8.2, 6.4], {
  at: 0.2, duration: 1.8, ease: spring({bounce: 0.05}),
})
film.cursor([970, 465], [{at: 3, sound: 'click.wav'}])
console.log(JSON.stringify(film))
```

Supply your own `click.wav` or omit `sound`. Clicks schedule the ripple and sound at the same time. `track` accepts `linear`, `easeOut`, `easeInOut` (default), a spring or a function of normalized progress. Add `loop: true` to repeat the motion. Use `stagger(index, {at, gap})` for successive starts, or `film.sample(({seconds}) => Math.sin(seconds))` for custom tracks. Time values are in seconds. A script edit takes effect after you regenerate the JSON.

### Mix sound on a stage

A stage can include an `audio` array. Use `--audio score.wav` to add a soundtrack from the command line. The mixer pads short audio with silence and trims long audio to the picture.

```json
{
  "audio": [
    {"src": "room.wav", "volume": 0.2, "loop": true, "duration_sec": 4, "fade_in_sec": 0.3, "fade_out_sec": 0.5},
    {"src": "click.wav", "at": 3, "start_sec": 0.02}
  ]
}
```

`at` places the sound on the timeline. `start_sec` skips the beginning of the source. Both default to zero. Volume is a linear multiplier, default 1. Levels add, so leave headroom for overlapping sounds. A fade-out needs an explicit duration. Preview PNGs are silent.

### Automate rendering

`studio inspect` accepts either a shot list or a stage without opening a GPU. It reports frame count, fps, dimensions, assets, media timing, warnings and either shot spans and cuts or surface names, fonts and cues. A missing file produces a warning. A malformed timeline fails. Probing video requires `ffprobe`.

Use `--json` on `stage`, `render` or `pipe` to read one JSON object per stdout line. During encoding, `progress.frame` is the absolute frame index and `progress.done` counts frames in this export. `frames` is null for unknown stream lengths. The `done` event names the output. Review sessions emit `still`, `sheet` or recoverable `error` events. Diagnostics stay on stderr. `render --raw` reserves stdout for pixels.

## Film a software showcase

A film starts from a stitched 2x full-page screenshot (`full-page.png`), a declarative shot list (`examples/understudy.json`), and an optional Radiance `.hdr` studio environment (omitting `--hdri` falls back to a built-in synthetic studio lightmap).

```bash
# 1. Check timeline math, planned cut frames, and pacing warnings
studio validate examples/understudy.json

# 2. Render 960x540 start/end frames per shot + contact sheet + screen-fill QC
studio preview examples/understudy.json \
  --page full-page.png \
  --hdri studio.hdr \
  -o preview-sheet.png

# 3. Render 1080p frames on GPU and encode a BT.709 H.264 MP4
studio render examples/understudy.json \
  --page full-page.png \
  --hdri studio.hdr \
  --encoder videotoolbox \
  --crf 20 \
  -o film.mp4

# 4. Verify frame count, fps, cut blinks, non-cut luma stability, and stray jumps
studio qc film.mp4 --shots examples/understudy.json --contact-sheet qc-sheet.png
```

`--page` (and `page_image` in `shots.json`) also accepts a video clip (`.mp4`, `.mov`, `.webm`, `.mkv`) decoded via `ffmpeg` or an image frame sequence (directory or printf pattern like `frames/frame_%04d.png`) so live Playwright/Chrome recordings can be filmed inside 3D hardware with DoF and hardware encoding. Pass `--overlay hud/` (transparent PNG, RGBA frame sequence, or alpha video such as VP9+alpha WebM) to composite an external Chrome HUD in sRGB after the film finish.

`studio preview` catches framing leaks and legibility problems in under 0.3 s before encoding a full timeline. Pass `--finish <space-black|silver>` and `--companion-device <slug>` / `--companion-page <path>` (or set `companion` in `shots.json`) to preview batched hardware stills and optical brackets; single-frame shots (`start_frame == end_frame`) render once (`shot-{n}.png`) instead of duplicating start/end tiles. `studio qc` exits non-zero if `ffprobe` metadata diverges from the shot list (or `--stage`, `--expected-frames`, `--expected-fps`), a cut blinks on adjacent frames, non-cut luminance jumps exceed `3.0/255`, or a non-cut frame difference exceeds `18.0`.

## Render 3D optical photographs

`studio photo` renders a single full-resolution PNG with physical thin-lens Depth of Field, HDRI glass reflections, halation, chromatic aberration, and film grain. Passing `--recipe`, `--unclamped`, `--desk-tex`, or `--dist-h` enables the full 3D unibody laptop chassis (flat-wall tapered base, raised ANSI keyboard with Touch ID ring, micro-perforated speaker grilles, side I/O ports, trackpad, and desk plane).

```bash
# Three-quarter silver MacBook Pro on a textured desk
studio photo \
  --recipe desk-three-quarter \
  --finish silver \
  --page full-page.png \
  --hdri studio.hdr \
  --desk-tex wood.jpg \
  -o desk.png

# Full device hero in space black with custom scroll and focus overrides
studio photo \
  --recipe full-device \
  --finish space-black \
  --page full-page.png \
  --scroll 240 \
  --f-number 2.2 \
  -o full.png

# 3D iPhone 18 Pro (with Dynamic Island cutout and side buttons) or multi-device Studio Display + iPhone hero
studio photo --device iphone-18-pro --recipe full-device --finish silver \
  --page mobile.png --no-chrome -o iphone.png

studio photo --device studio-display --recipe full-device --finish silver \
  --page desktop.png --companion-device iphone-18-pro --companion-page mobile.png \
  -o hero-pair.png
```

Available `--recipe` presets: `straight-on`, `low-closeup`, `text-macro`, `edge-macro`, `square-shallow`, `desk-three-quarter`, `full-device`. 3D ray-cast hardware shells cover MacBook Pro laptops (unibody base, keyboard, ports), Studio Display (aluminum enclosure + L-stand), iPhones (titanium/aluminum band, Dynamic Island, side buttons), iPad Pro, and iPhone Duo, plus `--companion-device` / `--companion-page` (or `companion` in `shots.json`) for multi-device framing on one desk. Any camera flag (`--yaw`, `--pitch`, `--tilt`, `--aim-u`, `--aim-v`, `--focus-u`, `--focus-v`, `--dist-scale`, `--dist-h`, `--f-number`, `--hdri-rot`) overrides the recipe's value; `--page-time <sec>` seeks video/sequence `--page` inputs. Omitting `--desk-tex` uses a procedural walnut surface. Pass `--qc` to evaluate in-memory screen-fill and legibility checks on the rendered image, print a JSON summary (`passed`, `screen_fill`, `legibility`), and exit non-zero on legibility failures or clamped screen-fill leaks.

## Frame screenshots in deterministic 2D hardware

`studio frame` generates exact-dimension SVG or PNG device frames directly from millimetre hardware specs (`DeviceSpec`), compositing screenshots inside the screen cutout without stretching and keeping notches or Dynamic Islands above screen media.

```bash
# Transparent 2D PNG frame with screenshot cropped from top-center (--fit cover)
studio frame --device iphone-18-pro --input app.png -o framed.png

# Standalone SVG frame on a solid backdrop
studio frame --device macbook-pro-14 --svg --bg "#f4f4f5" -o macbook.svg
```

Run `studio devices` to print every supported device slug, logical screen size, browser-chrome-adjusted page viewport, and physical screen size in millimetres.

## Stitch 2x viewport captures

Full-page screenshots captured as overlapping 2x viewport slices can be stitched from a `slices.json` manifest before rendering:

```bash
studio stitch capture/slices.json -o full-page.png
```

Manifest format (`camelCase` keys):

```json
{
  "viewW": 1512,
  "viewH": 893,
  "scale": 2,
  "totalH": 2578,
  "slices": [
    { "file": "slice-00.png", "requestedY": 0, "cropTop": 0, "sliceH": 893 },
    { "file": "slice-01.png", "requestedY": 893, "cropTop": 40, "sliceH": 893 }
  ]
}
```

`cropTop` and `sliceH` are in logical CSS pixels; `stitch` multiplies by `scale` and resolves relative `file` paths against the manifest directory.

## Build contact sheets

`studio sheet` decodes any mix of images in parallel and tiles them into an aspect-ratio-safe contact sheet PNG (letterboxing or pillarboxing frames whose aspect ratio differs from the first image onto `#0a0a0c` instead of stretching):

```bash
studio sheet shot-1.png shot-2.png mobile.png -o sheet.png --cols 3 --tile-width 720 --gap 8
```

When `--cols` is omitted, it defaults to `1` for a single image, `2` for 2–4 images, and `3` for 5+. Defaults: `--tile-width 720`, `--gap 8`.

## Film a stage

A stage is a set of flat surfaces (screenshots, cards, a floor) filmed by one orbit camera, plus a flat overlay for titles. Every property is a track over time, so `studio stage` renders any frame directly and a film re-renders in seconds.

```bash
# Review frames at chosen times, plus an in-memory contact sheet (no re-decode)
studio stage stage.json --at 0,2.5,6 --contact-sheet review-sheet.png --sheet-cols 3 --sheet-tile-width 720

# The whole film, with a soundtrack; --scale 2 renders a 1080p stage at 4K
studio stage stage.json --encoder videotoolbox --audio score.wav --scale 2 -o film.mp4

# Stream code-mode per-frame NDJSON transforms over stdin + composite a transparent Chrome overlay
node choreography.mjs | studio stage stage.json --motion - --overlay hud/ --encoder videotoolbox -o film.mp4
```

```json
{
  "duration_sec": 8,
  "camera": { "target": [0, 0, 0], "distance": [[0, 2.6], [5, 12]], "elevation_deg": 60, "aperture": 0.04 },
  "pool": { "radius": 6 },
  "surfaces": [
    { "name": "floor", "size": [80, 80], "position": [0, -0.02, 0], "rotation_deg": [-90, 0, 0], "color": "#f4f4f5", "pool": { "dim": 0.03 } },
    { "name": "page", "size": [14.4, 9], "position": [0, 0, 0], "rotation_deg": [-90, 0, 0],
      "corner_radius": 0.18, "edge": { "color": "#dddddd", "width": 0.026 },
      "textures": [
        { "src": "recording.mp4", "loop": false, "start_sec": 0 },
        { "from": 3, "src": "frames/frame_%04d.png", "fps": 30, "wipe": { "duration_sec": 1.4, "from": "right", "caret": { "color": "#ff5a36", "width": 0.03, "glow": 0.2, "glow_radius": 0.26 } } }
      ] }
  ],
  "overlay": [
    { "type": "spotlight", "rect": [360, 180, 1200, 720], "dim": 0.55, "radius": 18, "feather": 10 },
    { "type": "cursor", "x": [[0, 420], [1.2, 960]], "y": [[0, 620], [1.2, 540]], "size": 28,
      "clicks": [{ "at": 1.2, "duration_sec": 0.45, "radius": 44, "color": "#ff5a36" }] },
    { "type": "layer", "src": "chrome-hud.webm", "from": 0, "opacity": 1.0 },
    { "type": "text", "text": "Every language.", "center": [960, 540], "font": { "family": "Georgia", "size": 92, "color": "#111111" },
      "rise": { "at": 6, "offset": 22, "blur": 6 }, "stagger": 0.2 }
  ]
}
```

- **Tracks.** Any number field (including `rotation_deg` axes) takes a constant (`2.6`), eased keys (`[[0, 2.6], [5, 12]]`), pre-sampled per-frame values (`[2.6, 2.7, 2.9, ...]`), or `{ "frames": [...], "fps": 60 }`. For external code-mode choreography (springs, beat sync, procedural layouts), pass `--motion motion.ndjson` or `--motion -` (stdin) with one JSON override per line: `{"camera": {"distance": 5.5}, "surfaces": {"page": {"position": [0, 0.2, 0], "rotation_deg": [-85, 4, 0]}}}`.
- **Camera.** It orbits `target` (Y up): elevation 90 looks straight down, azimuth 0 looks toward -Z, and the vertical field of view is `2·atan(10.125 / focal_mm)`. A point at view depth `z` blurs by `aperture · height · |z − distance| / z` pixels, capped at `max_blur_px`.
- **Surfaces.** A surface lies in its local XY plane; `rotation_deg: [-90, 0, 0]` lays it on the floor. It is a `color` or a list of `textures` shown from their `from` time. Each texture `src` can be a PNG/JPEG/SVG, a video clip decoded via `ffmpeg`, or an image frame sequence (directory or printf pattern) with optional `fps`, `loop`, and `start_sec`. A texture can `wipe` in over the previous one, and can carry a sharper `detail` image for one region, used only while the camera is within `max_distance`. `corner_radius`, `edge`, `feather` (a soft edge, for shadows) and `opacity` shape it; `pool` darkens it away from the stage's light pool, which follows the camera target.
- **Overlay.** `rect`, `image`, `text`, `layer` (external transparent RGBA frame sequence or alpha video such as Chrome VP9+alpha WebM / ProRes 4444), `cursor` (with `style`: `arrow`/`pointer`/`dot` and `clicks` ripple + press dip), `ripple`, and `spotlight` (softly feathered rounded-rect cutout dimming) in stage pixels, drawn over the finished picture (no vignette, tone, or grain) and blended in sRGB like CSS. `fonts` adds TTF or OTF files to the system fonts.
- **Finish.** `--tone neutral` (the default) keeps colors exact; `--tone film` adds the photographic highlight shoulder. `--vignette` and `--grain` set the rest.

## Pipe external RGBA streams to GPU encoding

`studio pipe` exposes the shared GPU post-finish, optional post-finish sRGB overlay compositor, BT.709 `NV12`/`YUV420p` compute packer, `ffmpeg` VideoToolbox/x264 encoder, and `studio qc` gate directly to external headless Chrome, Playwright, or WebGL frame producers. Pass `--pixel-format rgba16f` for linear binary16 HDR streams (`width * height * 8` bytes per frame), `--dof` to drive half-resolution optical bokeh from signed CoC pixels in `.a`, `--input-raw <path>` to read a packed raw frame file, `--expected-frames <N>` to verify stream length, or a `.png` output path to render a single graded still without FFmpeg. See [custom engines](docs/engines.md) for the full WGSL and producer protocols.

```bash
# Stream packed width*height*4 RGBA8 frames on stdin straight into VideoToolbox H.264 + QC
node render-frames.mjs | studio pipe \
  --width 1920 --height 1080 --fps 60 \
  --encoder videotoolbox --qc \
  -o render.mp4

# Stream linear HDR RGBA16F + signed CoC frames through optical DoF, halation, and film shoulder
node render-hdr.mjs | studio pipe \
  --width 1920 --height 1080 --fps 30 \
  --pixel-format rgba16f --dof --tone film --halation 0.35 \
  --expected-frames 120 --encoder videotoolbox --qc \
  -o hdr.mp4

# Grade a packed rgba16f raw frame file straight to PNG through the warm GPU daemon
studio pipe --input-raw frame.rgba16f \
  --width 1920 --height 1080 --pixel-format rgba16f \
  --dof --tone film -o still.png

# Encode a frame sequence with film finish, transparent Chrome HUD overlay, and audio
studio pipe --input frames/frame_%04d.png --fps 30 \
  --tone film --grain 0.015 --vignette 0.08 \
  --overlay hud/ --audio score.wav \
  --encoder videotoolbox --qc \
  -o finished.mp4
```

## Workspace architecture

```mermaid
flowchart LR
    device[understudy-build-device] --> optics[understudy-build-optics]
    device --> chrome[understudy-build-chrome]
    device --> lens[understudy-build-lens]
    optics --> lens
    stage[understudy-build-stage] --> lens
    optics --> qc[understudy-build-qc]
    chrome --> cli[studio CLI]
    lens --> cli
    stage --> cli
    qc --> cli
```

- `understudy-build-device` (`crates/device`): hardware geometry in millimetres and logical points, cutout specs, and deterministic 2D SVG generation (`DeviceId`, `DeviceSpec`).
- `understudy-build-optics` (`crates/optics`): pure-math camera solver (`full_fill_distance`, `level_pitch`, frustum aim clamping), 35mm-equivalent Circle of Confusion, photo recipes, and `ShotList` timeline evaluation.
- `understudy-build-chrome` (`crates/chrome`): 2x slice stitching (`stitch_slices`), SVG-to-RGBA synthetic macOS/Safari chrome (`render_browser_chrome`), and 2D device-frame compositing (`render_device_frame`).
- `understudy-build-stage` (`crates/stage`): the stage format, keyed tracks, the orbit camera, per-frame evaluation (`Stage::frame`), and image, SVG and text rasterization with a shared font database.
- `understudy-build-lens` (`crates/lens`): headless `wgpu` renderer. Three scene producers (the ray-marched laptop `LensEngine`, the raster + custom WGSL shader stage `StageEngine`, and the external frame pipe `PipeEngine`) feed one shared post chain with lazy pipeline compilation: single-pass shared-memory compute mipmaps, half-resolution trig-free optical bokeh DoF, and fused film-finish + BT.709 `YUV420p`/`NV12` compute packing with a 4-slot staging ring.
- `understudy-build-qc` (`crates/qc`): border screen-fill checks, luminance contrast checks, parallel contact sheets, and single-decode `ffmpeg` `signalstats`/`tblend` video verification.
- `understudy-build-studio` (`crates/cli`): `studio` binary wiring all six crates together with a transparent per-binary warm GPU + Node 24 daemon on Unix (`studio daemon status|stop`).

## Shot list contract

A `shots.json` file deserializes into `ShotList`. See [examples/understudy.json](examples/understudy.json) for a full six-shot film.

- Every animated camera parameter (`aim_u`, `aim_v`, `focus_u`, `focus_v`, `yaw_deg`, `pitch_deg`, `dist_scale`, `dist_in_screen_heights`, `f_number`, `scroll_pt`, `roll_deg`) accepts either a scalar constant (`11.0`) or a `[start, end]` range (`[-22.0, -17.0]`).
- `page_height_pt` must match the logical CSS height of the stitched page (for example, a 2x screenshot of `3024x5156` has `page_height_pt: 2578.0`).
- `clamp_to_screen` defaults to `true`, keeping all four frustum corners inside the active screen so bezels and background never leak into close-up film shots. Set `clamp_to_screen: false` (or `dist_in_screen_heights`) to show hardware edges or the 3D laptop chassis.
- `align_top: true` pins the top of the frame to the top of the screen so macOS/Safari chrome stays anchored during turns or scrolls.
- `rack_window: [0.20, 0.52]` restricts focus interpolation (`focus_u`, `focus_v`) to a normalized sub-window of the shot while camera motion continues on the shot's `easing` (`glide`, `ease-out`, `ease-in-out`, or `linear`).
- `page_image` and `hdri_path` may be embedded in the JSON (relative to the JSON file) so `--page` and `--hdri` can be omitted on the CLI; `page_image` can point to a static image, a video clip, or an image frame sequence (with optional `page_fps`, `page_loop`, `page_start_sec`).
- Shots may optionally attach a 3D screen-space `pointer` (`u`, `v`, `opacity`, `scale`, `click_at`) and `spotlight` (`rect`, `dim`, `radius`) rendered on the tilted display glass before reflections and DoF, and `ShotList` may include a `companion` device (`device`, `page_image`, `offset_m`, `yaw_deg`, `tilt_deg`) for multi-device 3D framing.
- `validate` prints advisory warnings when a shot is shorter than `2.5s` or scrolls faster than `350` CSS px/s.

## Encoding and performance

| Flag | Default | Tradeoff |
| --- | --- | --- |
| `--encoder x264` | default | Cross-platform software H.264 fed planar `yuv420p` directly from GPU; defaults to `--preset slow --crf 14` for archival quality. Presets: `ultrafast`, `superfast`, `veryfast`, `fast`, `medium`, `slow`. |
| `--encoder videotoolbox` | macOS only | Hardware H.264 fed native biplanar `nv12` directly from GPU (`-q:v 78` when `--crf <= 16`, else `65`). Saturates Apple Silicon's hardware encoder (~320 fps end-to-end at 1080p on M1 Max, 735 frames in ~2.3 s). |
| `--web-out <path>` | omitted | Runs a second `libx264 -preset slow -crf 22` pass from the master MP4 for compact web delivery. |
| `--raw` | false | Streams packed `RGB24` frames to `stdout` instead of invoking `ffmpeg`. |

Constraints and defaults:

- Direct GPU `YUV420p`/`NV12` packing activates whenever `width >= 32`, `height >= 32`, `width % 8 == 0`, and `height % 2 == 0`; other dimensions fall back to `RGBA8` readback + `rgb24` pipe.
- Radiance `.hdr` environments wider than `1024 px` are power-of-two box-downsampled on load (`HdriImage::load_max_width`) with an exact `lod_bias` so mipmapped reflections match full resolution at 16x lower upload cost.
- On Unix, `studio` transparently auto-spawns a per-binary warm daemon that keeps the GPU device, dependency-stamped `StageEngine`/`PipeEngine` caches, and a Node 24 authoring worker hot across commands (bringing warm interactive operations to 4–37 ms). Inspect or stop it with `studio daemon status|stop`, tune idle exit with `STUDIO_DAEMON_IDLE_SEC` (default `120`), or bypass it with `STUDIO_NO_DAEMON=1`. See [performance](docs/performance.md).
- `studio render` spawns `ffmpeg`, decodes images, and initializes `wgpu` concurrently.

## Use as Rust libraries

The crates are workspace-local (`publish = false`) and can be consumed via git dependencies:

```rust
use understudy_build_device::{ChassisFinish, DeviceId};
use understudy_build_lens::{HdriImage, LensConfig, LensEngine, YuvFormat};
use understudy_build_optics::{PhotoRecipe, PhotoRecipeOptions, ThemeMode, Timeline};

let timeline = Timeline::build(PhotoRecipe::DeskThreeQuarter.into_shot_list(
    PhotoRecipeOptions {
        device: DeviceId::MacbookPro14,
        width: 1920,
        height: 1080,
        page_height_pt: 2578.0,
        domain: Some("understudy.build".into()),
        theme: ThemeMode::Dark,
        include_chrome: true,
        scroll_pt: 0.0,
    },
))?;

let page_image = image::open("full-page.png")?.to_rgba8();
let mut engine = LensEngine::new(LensConfig {
    device: timeline.device(),
    page_image,
    chrome_image: None,
    desk_image: None,
    hdri: HdriImage::synthetic_studio(256, 128),
    width: 1920,
    height: 1080,
    page_height_pt: 2578.0,
    include_chrome: true,
    render_chassis: true,
    finish: ChassisFinish::Silver,
    theme: ThemeMode::Dark,
    lid_tilt_rad: timeline.lid_tilt_rad(),
    hdri_rot_rad: 3.65,
    hdri_exposure: 0.65,
    glare: 0.09,
    screen_brightness: 0.94,
    grain_strength: 0.026,
})?;

let frame = engine.render_image(&timeline.frame(0)?)?;
frame.save("desk.png")?;

// Or stream pipelined BT.709 NV12 frames directly from GPU:
let cameras: Vec<_> = (0..timeline.total_frames())
    .map(|i| timeline.frame(i))
    .collect::<Result<_, _>>()?;
engine.render_stream_yuv(cameras, YuvFormat::Nv12, |_idx, _nv12_bytes| Ok(()))?;
```

## Development

The workspace pins its Rust toolchain in [rust-toolchain.toml](rust-toolchain.toml) (Edition 2024, resolver v3) and enforces workspace-wide `rustc`, `rustdoc`, and Clippy (`pedantic`, `nursery`, `cargo`, and curated `restriction` lints with `unsafe_code = "forbid"`) in [Cargo.toml](Cargo.toml).

Install the local check binaries once (requires `just` and `cargo-binstall`), then run the full CI gate locally:

```bash
just setup-tools
just ci
```

Individual checks mirror [.github/workflows/ci.yml](.github/workflows/ci.yml):

- Formatting & hygiene: `cargo fmt --all -- --check`, `taplo fmt --check`, `typos`, `jscpd crates/`
- Static analysis & docs: `cargo clippy --workspace --all-targets --all-features --locked -- -D warnings`, `RUSTDOCFLAGS="-D warnings" cargo doc --workspace --no-deps --locked`, `cargo hack check --workspace --feature-powerset --locked`
- Dependencies & supply chain: `cargo shear`, `cargo deny --locked check`, `cargo vet --locked`, `cargo auditable build --release --locked --bin studio`
- Tests & mutations: `cargo nextest run --workspace --locked`, `cargo test --workspace --doc --locked`, `just mutants-diff`

Run `just test-cli` with Node 24, FFmpeg and a GPU for CLI, live review and TypeScript authoring tests.

GPU tests in `understudy-build-lens` run headless against the system `wgpu` adapter and require a GPU or software Vulkan/Metal driver.

## License

MIT
