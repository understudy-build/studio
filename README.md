# studio

Offline GPU renderer and composable Rust workspace that turns captured UI screenshots into 3D optical software films, studio photographs, and deterministic 2D hardware frames without a browser or screen recorder.

## Install

Requires Rust (edition 2024), a Metal, Vulkan, or DX12 GPU (`wgpu`), and `ffmpeg` + `ffprobe` on `PATH` for `render` and `qc`.

```bash
git clone https://github.com/understudy-build/studio.git
cd studio
cargo build --release --bin studio
```

The compiled binary is `./target/release/studio`. Run `cargo install --path crates/cli` to place `studio` on your `PATH`.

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

`studio preview` catches framing leaks and legibility problems in under 0.3 s before encoding a full timeline. `studio qc` exits non-zero if `ffprobe` metadata diverges from the shot list, a cut blinks on adjacent frames, non-cut luminance jumps exceed `3.0/255`, or a non-cut frame difference exceeds `18.0`.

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
```

Available `--recipe` presets: `straight-on`, `low-closeup`, `text-macro`, `edge-macro`, `square-shallow`, `desk-three-quarter`, `full-device`. Any camera flag (`--yaw`, `--pitch`, `--tilt`, `--aim-u`, `--aim-v`, `--focus-u`, `--focus-v`, `--dist-scale`, `--dist-h`, `--f-number`, `--hdri-rot`) overrides the recipe's value. Omitting `--desk-tex` uses a procedural walnut surface.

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

## Film a stage

A stage is a set of flat surfaces (screenshots, cards, a floor) filmed by one orbit camera, plus a flat overlay for titles. Every property is a track over time, so `studio stage` renders any frame directly and a film re-renders in seconds.

```bash
# Review frames at chosen times, as PNGs next to the stage file
studio stage stage.json --at 0,2.5,6

# The whole film, with a soundtrack; --scale 2 renders a 1080p stage at 4K
studio stage stage.json --encoder videotoolbox --audio score.wav --scale 2 -o film.mp4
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
        { "src": "page.en.png" },
        { "from": 3, "src": "page.ar.png", "wipe": { "duration_sec": 1.4, "from": "right", "caret": { "color": "#ff5a36", "width": 0.03, "glow": 0.2, "glow_radius": 0.26 } } }
      ] }
  ],
  "overlay": [
    { "type": "text", "text": "Every language.", "center": [960, 540], "font": { "family": "Georgia", "size": 92, "color": "#111111" },
      "rise": { "at": 6, "offset": 22, "blur": 6 }, "stagger": 0.2 }
  ]
}
```

- **Tracks.** Any number field that changes over time takes a constant (`2.6`) or keys (`[[0, 2.6], [5, 12]]`), eased in and out between keys.
- **Camera.** It orbits `target` (Y up): elevation 90 looks straight down, azimuth 0 looks toward -Z, and the vertical field of view is `2·atan(10.125 / focal_mm)`. A point at view depth `z` blurs by `aperture · height · |z − distance| / z` pixels, capped at `max_blur_px`.
- **Surfaces.** A surface lies in its local XY plane; `rotation_deg: [-90, 0, 0]` lays it on the floor. It is a `color` or a list of `textures` shown from their `from` time. A texture can `wipe` in over the previous one, and can carry a sharper `detail` image for one region, used only while the camera is within `max_distance`. `corner_radius`, `edge`, `feather` (a soft edge, for shadows) and `opacity` shape it; `pool` darkens it away from the stage's light pool, which follows the camera target.
- **Overlay.** `rect`, `image` and `text` elements in stage pixels, drawn over the finished picture (no vignette or grain) and blended in sRGB like CSS. Text rises in word by word (`rise`, `stagger`, `order`), with an optional `marker` dot and an `underline` that draws in. `fonts` adds TTF or OTF files to the system fonts.
- **Finish.** `--tone neutral` (the default) keeps colors exact; `--tone film` adds the photographic highlight shoulder. `--vignette` and `--grain` set the rest.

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
- `understudy-build-lens` (`crates/lens`): headless `wgpu` renderer. Two scene passes, the ray-marched laptop (`LensEngine`) and the raster stage (`StageEngine`), feed one shared post chain: single-pass shared-memory compute mipmaps, half-resolution trig-free optical bokeh DoF, and fused film-finish + BT.709 `YUV420p`/`NV12` compute packer with a 4-slot staging ring.
- `understudy-build-qc` (`crates/qc`): border screen-fill checks, luminance contrast checks, contact sheets, and single-decode `ffmpeg` `signalstats`/`tblend` video verification.
- `understudy-build-studio` (`crates/cli`): `studio` binary wiring all six crates together.

## Shot list contract

A `shots.json` file deserializes into `ShotList`. See [examples/understudy.json](examples/understudy.json) for a full six-shot film.

- Every animated camera parameter (`aim_u`, `aim_v`, `focus_u`, `focus_v`, `yaw_deg`, `pitch_deg`, `dist_scale`, `dist_in_screen_heights`, `f_number`, `scroll_pt`, `roll_deg`) accepts either a scalar constant (`11.0`) or a `[start, end]` range (`[-22.0, -17.0]`).
- `page_height_pt` must match the logical CSS height of the stitched page (for example, a 2x screenshot of `3024x5156` has `page_height_pt: 2578.0`).
- `clamp_to_screen` defaults to `true`, keeping all four frustum corners inside the active screen so bezels and background never leak into close-up film shots. Set `clamp_to_screen: false` (or `dist_in_screen_heights`) to show hardware edges or the 3D laptop chassis.
- `align_top: true` pins the top of the frame to the top of the screen so macOS/Safari chrome stays anchored during turns or scrolls.
- `rack_window: [0.20, 0.52]` restricts focus interpolation (`focus_u`, `focus_v`) to a normalized sub-window of the shot while camera motion continues on the shot's `easing` (`glide`, `ease-out`, `ease-in-out`, or `linear`).
- `page_image` and `hdri_path` may be embedded in the JSON (relative to the JSON file) so `--page` and `--hdri` can be omitted on the CLI.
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

GPU tests in `understudy-build-lens` run headless against the system `wgpu` adapter and require a GPU or software Vulkan/Metal driver.

## License

MIT
