# studio

Composable Rust primitives for framing, photographing, filming, and verifying software on real screens.

## Workspace crates

- `understudy-build-device` (`crates/device`): hardware geometry (mm, pt, bezels, cutouts, tilt) and deterministic 2D SVG frames.
- `understudy-build-optics` (`crates/optics`): pure-math camera framing (`full_fill_distance`, `level_pitch`, frustum aim clamping), 35mm-equivalent Circle of Confusion, and declarative `ShotList` timeline evaluation.
- `understudy-build-chrome` (`crates/chrome`): 2x viewport slice stitching (`slices.json`), synthetic macOS/Safari chrome, and 2D device-frame compositing.
- `understudy-build-lens` (`crates/lens`): headless `wgpu` Metal/Vulkan renderer (RGBE `.hdr` loader, mipmapped 16x anisotropic screen, physical optical DoF, linear-to-knee tone curve, seeded film grain).
- `understudy-build-qc` (`crates/qc`): screen-fill border checks, legibility luminance checks, contact sheets, and `ffprobe`/`signalstats`/`tblend` video verification.
- `understudy-build-studio` (`crates/cli`, binary `studio`): CLI composing the five primitives.

## Quick usage

```bash
# List hardware specs and page viewports
cargo run --release -- devices

# Validate a declarative shot list
cargo run --release -- validate examples/understudy.json

# Render 960x540 start/end preview frames + contact sheet + screen-fill QC
cargo run --release -- preview examples/understudy.json --page full-page.png --hdri room.hdr -o contact-sheet.png

# Render 1080p offline on GPU and encode BT.709 H.264 MP4 (fast hardware encode on macOS, or archival libx264)
cargo run --release -- render examples/understudy.json --page full-page.png --hdri room.hdr --encoder videotoolbox --crf 20 -o film.mp4
cargo run --release -- render examples/understudy.json --page full-page.png --hdri room.hdr --encoder x264 --preset fast --crf 20 -o film.mp4

# Verify timing, cut blinks, non-cut luma stability, and stray jumps on the encoded MP4
cargo run --release -- qc film.mp4 --shots examples/understudy.json --contact-sheet final-sheet.png

# Render a standalone 2D PNG device frame or full-3D optical photograph (with laptop chassis, keyboard, and desk)
cargo run --release -- frame --device iphone-18-pro --input shot.png -o framed.png
cargo run --release -- photo --recipe desk-three-quarter --finish silver --page full-page.png --hdri room.hdr --desk-tex wood.jpg -o desk.png
cargo run --release -- photo --recipe full-device --finish space-black --page full-page.png --hdri room.hdr --desk-tex wood.jpg -o full.png
```
