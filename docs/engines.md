# Run custom WGSL shaders and external engines

Compose bespoke WGSL shaders, WebGL/WebGPU simulations, or native frame generators inside Studio's camera, timeline, optical finish, and review loop.

```mermaid
flowchart LR
    wgsl["WGSL shader()"] -->|HDR + signed CoC| stage[StageEngine]
    prod["External producer()"] -->|raw RGBA8 / RGBA16F| route{Full-frame neutral?}
    route -->|single full-frame scene| pipe[studio pipe]
    route -->|multi-surface / composited| stage
    stdin["External process stdout"] -->|rgba8 / rgba16f + CoC| pipe
    stage --> post["Optical DoF + film finish + BT.709 YUV"]
    pipe --> post
    post --> out["PNG still / MP4 + studio qc"]
```

Choose the seam that matches your engine:

- Use `shader()` for WGSL fragment and compute passes that run directly on Studio's GPU with zero serialization.
- Use `producer()` for WebGL, headless Chrome, or standalone binaries that need Studio's cue clock, camera basis, caching, and `pack` portability.
- Use `studio pipe` directly when an external process already owns its timeline and only needs optical DoF, film finish, BT.709 hardware encoding, or QC.

## Native WGSL shader (`shader()`)

Save `cloud.wgsl` beside your film script:

```wgsl
struct Studio {
  position: vec4<f32>,          // xyz = camera eye, w = tan(vfov / 2)
  right: vec4<f32>,             // xyz = camera right, w = aspect
  up: vec4<f32>,                // xyz = camera up, w = near
  forward: vec4<f32>,           // xyz = camera forward, w = far
  dof: vec4<f32>,               // x = focus, y = coc_scale, z = max_blur_px, w = frame_index
  timing: vec4<f32>,            // x = time_sec, y = dt_sec, z = width_px, w = height_px
  pool: vec4<f32>,              // xyz = pool center, w = pool radius (0 when unused)
  params: array<vec4<f32>, 16>, // up to 64 scalar tracks packed 4 per vec4
};

@group(0) @binding(0) var<uniform> studio: Studio;
@group(0) @binding(1) var<storage, read_write> state: array<f32>;
@group(0) @binding(2) var<storage, read> state_in: array<f32>;

@compute @workgroup_size(64)
fn cs_main(@builtin(global_invocation_id) id: vec3<u32>) {
  if (id.x >= 1024u) { return; }
  state[id.x] = state[id.x] + studio.timing.y * (0.25 + studio.params[0].x);
}

@fragment
fn fs_main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
  let acc = state_in[0];
  let sky = vec3<f32>(0.15 + 0.4 * uv.x, 0.25 + 0.3 * uv.y, 0.45 + 0.25 * sin(acc));
  return vec4<f32>(sky, 0.0);
}
```

Attach it inside a director scene:

```ts
import { direct } from './director.ts'

const film = direct({ width: 1920, height: 1080, fps: 30, style: 'precision' })
film.scene('clouds', ({ shader, mark, title, hold }) => {
  const peak = mark('peak', { at: 0.6 })
  shader('cloud.wgsl', {
    params: [(t) => 0.15 + 0.25 * Math.min(1, t / Math.max(0.1, peak.at))],
    compute: { workgroups: [16, 1, 1], stateFloats: 1024, substeps: 4, warmupFrames: 4 },
  })
  title('Sky', { after: peak, duration: 0.4 })
  hold(2.0)
})
export default film
```

```sh
studio export sky.ts --frame 12 -o frame12.png
studio export sky.ts --retime clouds.peak=0.9 --strict -o sky.mp4
```

Behavior and constraints:

- The fragment output is linear HDR RGB in `.rgb` and signed Circle of Confusion in pixels in `.a` (negative = foreground, positive = background). Returning `0.0` in `.a` disables blur for that pixel.
- `compute` is optional. Omit bindings `1` and `2` when you do not declare `compute`. Defaults: `entry: "fs_main"`, `compute.entry: "cs_main"`, `stateFloats: 1024`, `substeps: 1`, `warmupFrames: 0`.
- Limits: at most 64 scalar `params`, `workgroups` axes in `1..=65535`, `stateFloats` in `1..=67108864` (256 MiB), `substeps` in `1..=64`, `warmupFrames` in `0..=4096`. Each scene allows at most one `shader()`.
- Stateful compute clears `state` to zero before warmup, then batches all warmup and frame substeps into one `wgpu` compute pass via dynamic uniform offsets. Stepping forward to a later frame on the same warm engine resumes from the prior frame's state instead of replaying from zero; jumping backward resets and replays deterministically.
- A scene with `shader()` and no surfaces or overlays skips raster pipeline compilation and render targets entirely. Invalid WGSL fails cleanly with a shader diagnostic instead of panicking.
- `studio pack` copies the `.wgsl` source into `assets/` so packed films render without the TypeScript script.
- In raw stage JSON, set `"shader": { "src": "cloud.wgsl", "entry": "fs_main", "params": [...], "compute": { "entry": "cs_main", "workgroups": [16, 1, 1], "state_floats": 1024, "substeps": 4, "warmup_frames": 4 } }`. Motion overrides can also replace `shader_params` per frame via `--motion`.

## External frame producer (`producer()`)

Use `producer()` when your engine runs in its own process (headless WebGL/WebGPU, a C/Rust simulation binary, or a Python script).

```ts
import { direct } from './director.ts'

const film = direct({ width: 1280, height: 720, fps: 30, style: 'precision' })
film.scene('sim', ({ producer, camera, hold }) => {
  const sim = producer('CloudSim', {
    src: 'engine.mjs',
    files: ['palette.txt'],
    stateful: true,
    warmupFrames: 3,
    params: { density: (t) => 0.4 + 0.4 * t },
  })
  camera.frame(sim)
  hold(1.0)
})
export default film
```

For linear HDR and optical bokeh, add `pixelFormat: 'rgba16f', dof: true, tone: 'film', halation: 0.3` and emit `width * height * 8` bytes of IEEE 754 binary16 linear RGB plus signed CoC in `.a`.

Studio invokes `command` (default: `[process.execPath, src]` for `.js`/`.mjs`/`.cjs`/`.ts`, otherwise `[src]`), writes a JSON request to `STUDIO_REQUEST` and `stdin`, and reads exact packed pixel bytes for `emit_from..emit_to` from `stdout`.

```js
// engine.mjs (minimal rgba8 producer)
import { readFileSync, writeFileSync } from 'node:fs'

const req = JSON.parse(readFileSync(process.env.STUDIO_REQUEST, 'utf8'))
const regions = {}

for (const frame of req.frames) {
  // Always step stateful sims from req.from..req.to; only write emitted frames.
  if (frame.index < req.emit_from || frame.index >= req.emit_to) continue
  const buf = Buffer.alloc(req.width * req.height * 4)
  for (let i = 0; i < buf.length; i += 4) {
    buf[i] = 40; buf[i + 1] = 110; buf[i + 2] = 210; buf[i + 3] = 255
  }
  process.stdout.write(buf)
  regions[String(frame.index)] = { cloud: [0.25, 0.25, 0.5, 0.5] }
}

writeFileSync(process.env.STUDIO_REGIONS, JSON.stringify(regions))
```

Request payload (`STUDIO_REQUEST` / `stdin`):

```json
{
  "version": 1,
  "scene": "sim",
  "surface": "CloudSim",
  "src": "/abs/path/to/engine.mjs",
  "width": 1280,
  "height": 720,
  "fps": 30,
  "total_frames": 30,
  "from": 0,
  "to": 30,
  "emit_from": 0,
  "emit_to": 30,
  "stateful": true,
  "warmup_frames": 3,
  "pixel_format": "rgba8",
  "marks": {},
  "regions_out": "/tmp/.../regions.json",
  "frames": [
    {
      "index": 0,
      "time": 0.0,
      "dt": 0.0333333333,
      "camera": { "position": [0, 0, 1.5], "target": [0, 0, 0], "right": [1, 0, 0], "up": [0, 1, 0], "forward": [0, 0, -1], "fov_y_rad": 0.56, "tan_half_vfov": 0.289, "aspect": 1.778, "near": 0.075, "far": 69.0, "focus": 1.5, "aperture": 0.0, "coc_scale": 0.0, "max_blur_px": 24.0 },
      "params": { "density": 0.4 }
    }
  ]
}
```

Behavior, defaults, and caching:

- Defaults: `resolution` matches the stage, `stateful: false`, `warmupFrames: 0`, `pixelFormat: 'rgba8'`, `dof: false`, `tone: 'neutral'`, `halation: 0`. `dof: true` requires `pixelFormat: 'rgba16f'`.
- List extra input dependencies in `files` so edits invalidate `.studio/` cache entries. Studio hashes `src`, every file in `files`, command arguments, dimensions, timing, marks, and evaluated frames.
- `studio inspect` never spawns external producers. Stills and excerpts reuse an intact full-scene cache entry when present; otherwise `stateful: false` requests only the needed frame range, while `stateful: true` simulates from frame 0 through `emit_to` and emits only `emit_from..emit_to`.
- A single full-frame head-on producer scene with no overlays, shader, wipes, or rotation streams directly from the producer into `studio pipe` without an intermediate lossless encode/decode. Neutral `rgba8` stills encode straight to PNG in Node.
- Writing `{ "<frameIndex>": { "<regionName>": [x, y, width, height] } }` (normalized `0..1` bounds) to `STUDIO_REGIONS` surfaces those bounds under `producer_regions` in `studio explain`.
- `studio pack` bakes external producers into `assets/` so packed films play without executing external commands. In MCP mode, external producers require `--allow-scripts`.

## Direct HDR and DoF streaming (`studio pipe`)

Stream packed pixels from any external renderer straight into Studio's GPU optical finish, BT.709 `NV12`/`YUV420p` compute packer, FFmpeg encoder, and `studio qc`:

```sh
# Stream linear binary16 HDR + signed CoC frames from stdin to VideoToolbox H.264 + QC
node render-hdr.mjs | studio pipe \
  --width 1920 --height 1080 --fps 30 \
  --pixel-format rgba16f --dof --tone film --halation 0.35 \
  --expected-frames 120 --encoder videotoolbox --qc \
  -o hdr.mp4

# Grade a single packed rgba16f frame file directly to PNG (reuses the warm daemon GPU)
studio pipe --input-raw frame.rgba16f \
  --width 1920 --height 1080 --pixel-format rgba16f \
  --dof --tone film -o still.png
```

Pixel layout and flags:

- `--pixel-format rgba8` (default): `width * height * 4` bytes per frame, sRGB RGBA8.
- `--pixel-format rgba16f`: `width * height * 8` bytes per frame, IEEE 754 binary16 little-endian linear RGB plus signed Circle of Confusion in pixels in `.a`. Uploads directly into `PostChain` mip 0 with zero blit pass.
- `--dof` enables half-resolution optical bokeh from `.a` and requires `--pixel-format rgba16f`.
- `--input-raw <path>` reads packed `rgba8` or `rgba16f` frames from a file instead of stdin (conflicts with `--input`).
- Passing a `.png` output path renders a single frame and writes the PNG directly without spawning FFmpeg. `--expected-frames <N>` fails the video encode if the stream ends early or late.
