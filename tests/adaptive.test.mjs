import assert from 'node:assert/strict'
import { execFile, spawnSync } from 'node:child_process'
import { copyFileSync, existsSync, readFileSync, utimesSync, writeFileSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { test } from 'node:test'
import { promisify } from 'node:util'
import { binary, project } from './cli.mjs'

const execFileAsync = promisify(execFile)

function copyAuthor(cwd) {
  for (const name of ['director.ts', 'framing.ts', 'studio.ts']) {
    copyFileSync(resolve('author', name), join(cwd, name))
  }
}

function f32ToF16(val) {
  const buf = new ArrayBuffer(4)
  new Float32Array(buf)[0] = val
  const bits = new Uint32Array(buf)[0]
  const sign = (bits >>> 16) & 0x8000
  const exp = ((bits >>> 23) & 0xff) - 127 + 15
  const mant = bits & 0x007fffff
  if (exp <= 0) return sign
  if (exp >= 31) return sign | 0x7c00
  return sign | (exp << 10) | (mant >>> 13)
}

test('native WGSL shader pass runs through director, export, retime, aspect, and pack', (t) => {
  const { cwd, studio, rgb, count } = project(t)
  copyAuthor(cwd)
  writeFileSync(
    join(cwd, 'cloud.wgsl'),
    `
struct Studio {
  position: vec4<f32>,
  right: vec4<f32>,
  up: vec4<f32>,
  forward: vec4<f32>,
  dof: vec4<f32>,
  timing: vec4<f32>,
  pool: vec4<f32>,
  params: array<vec4<f32>, 16>,
};
@group(0) @binding(0) var<uniform> studio: Studio;
@group(0) @binding(1) var<storage, read_write> state: array<f32>;
@group(0) @binding(2) var<storage, read> state_in: array<f32>;

@compute @workgroup_size(1)
fn cs_main() {
  state[0] = state[0] + studio.timing.y;
}

@fragment fn fs_main(@location(0) uv: vec2<f32>) -> @location(0) vec4<f32> {
  let gain = studio.params[0].x;
  let acc = 0.25 + clamp(state_in[0] * 0.14, 0.0, 0.5);
  let sky = vec3<f32>(gain, acc, uv.y * 0.5);
  return vec4<f32>(sky, 0.0);
}
`,
  )
  writeFileSync(
    join(cwd, 'sky.ts'),
    `
import { direct } from './director.ts'

const film = direct({ width: 160, height: 96, fps: 24, style: 'precision' })
film.scene('clouds', ({ shader, mark, title, hold }) => {
  const peak = mark('peak', { at: 0.6 })
  shader('cloud.wgsl', {
    params: [(t) => 0.15 + 0.25 * Math.min(1, t / Math.max(0.1, peak.at))],
    compute: { workgroups: [1, 1, 1], stateFloats: 16, warmupFrames: 2 },
  })
  title('Sky', { after: peak, duration: 0.4, size: 18, rise: 0 })
  hold(1.0)
})
export default film
`,
  )

  const inspected = JSON.parse(studio('inspect', 'sky.ts', '--json'))
  assert.equal(inspected.kind, 'film')
  assert.equal(inspected.scenes[0].name, 'clouds')

  const review = JSON.parse(studio('review', 'sky.ts', '--strict', '--report-only', '--json'))
  assert.equal(review.passed, true)

  studio('export', 'sky.ts', '--frame', '0', '-o', 'f0.png')
  studio('export', 'sky.ts', '--frame', '12', '-o', 'f12.png')
  const p0 = rgb('f0.png')
  const p12 = rgb('f12.png')
  assert.ok(p12[0] > p0[0] + 25, `shader param should advance red channel: f0=${p0[0]} f12=${p12[0]}`)
  assert.ok(p12[1] > p0[1] + 5, `compute accumulator should advance green channel: f0=${p0[1]} f12=${p12[1]}`)

  // Retiming the mark shifts the shader parameter curve automatically.
  studio('export', 'sky.ts', '--retime', 'clouds.peak=0.9', '--frame', '12', '-o', 'f12-late.png')
  const p12Late = rgb('f12-late.png')
  assert.ok(p12Late[0] < p12[0] - 8, `retimed peak should lower frame 12 red: ${p12Late[0]} vs ${p12[0]}`)

  // Full MP4 export + strict QC.
  const lines = studio('export', 'sky.ts', '--strict', '-o', 'sky.mp4', '--json').trim().split('\n')
  const done = JSON.parse(lines.at(-1))
  assert.equal(done.event, 'done')
  assert.equal(count('sky.mp4'), done.frames)

  // Pack + verify bundles cloud.wgsl into assets/ and runs standalone without sky.ts.
  const packed = JSON.parse(studio('pack', 'sky.ts', '-o', 'packed', '--json'))
  assert.equal(JSON.parse(studio('verify', 'packed', '--json')).passed, true)
  const packedFilm = JSON.parse(readFileSync(packed.output, 'utf8'))
  assert.ok(packedFilm.scenes[0].stage.shader.src.startsWith('assets/'))
  studio('export', packed.output, '--frame', '12', '-o', 'from-pack.png')
  assert.deepEqual(rgb('from-pack.png'), p12)
})

test('external stateful producer receives camera and params, reports regions, caches, and packs', (t) => {
  const { cwd, studio, rgb, count } = project(t)
  copyAuthor(cwd)
  writeFileSync(join(cwd, 'palette.txt'), '30\n')
  writeFileSync(join(cwd, 'runs.log'), '')
  writeFileSync(
    join(cwd, 'engine.mjs'),
    `
import { appendFileSync, readFileSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'

const req = JSON.parse(readFileSync(process.env.STUDIO_REQUEST, 'utf8'))
appendFileSync(join(process.cwd(), 'runs.log'), req.emit_from + ':' + req.emit_to + '\\n')
const blueBase = Number(readFileSync(join(process.cwd(), 'palette.txt'), 'utf8').trim())

// Verify Studio passed full camera basis and stateful stepping range.
if (!req.frames.length || !req.frames[0].camera.forward || req.frames[0].camera.tan_half_vfov <= 0) {
  process.stderr.write('missing camera basis\\n')
  process.exit(2)
}

let state = req.warmup_frames * 20
const regions = {}
for (const f of req.frames) {
  state += Math.round((f.params.rate ?? 10) * f.dt)
  if (f.index >= req.emit_from && f.index < req.emit_to) {
    regions[String(f.index)] = {
      cloud: [0.25, 0.25, 0.5, 0.5],
      camera_z: [f.camera.position[2], 0, 0, 0],
    }
    const r = Math.min(255, state)
    const g = Math.min(255, Math.round(Math.abs(f.camera.position[0])))
    const b = Math.min(255, blueBase)
    const buf = Buffer.alloc(req.width * req.height * 4)
    for (let i = 0; i < buf.length; i += 4) {
      buf[i] = r
      buf[i + 1] = g
      buf[i + 2] = b
      buf[i + 3] = 255
    }
    process.stdout.write(buf)
  }
}
writeFileSync(req.regions_out, JSON.stringify(regions))
`,
  )
  writeFileSync(
    join(cwd, 'sim.ts'),
    `
import { direct } from './director.ts'

const film = direct({ width: 128, height: 96, fps: 20, style: 'precision' })
film.scene('sim', ({ producer, camera, hold }) => {
  const sim = producer('CloudSim', {
    src: 'engine.mjs',
    files: ['palette.txt'],
    resolution: [128, 96],
    stateful: true,
    warmupFrames: 3,
    params: { rate: (t) => 20 + t * 20 },
  })
  camera.orbit(sim, { from: -6, to: 6, duration: 0.4, aperture: 0 })
  hold(0.4)
})
export default film
`,
  )

  // studio inspect must NOT spawn the external producer.
  const inspected = JSON.parse(studio('inspect', 'sim.ts', '--json'))
  assert.equal(inspected.frames, 8)
  assert.equal(readFileSync(join(cwd, 'runs.log'), 'utf8'), '')

  // studio explain evaluates frame 3 and surfaces producer_regions!
  const explained = JSON.parse(studio('explain', 'sim.ts', '--frame', '3', '--json'))
  assert.deepEqual(explained.producer_regions.CloudSim.cloud, [0.25, 0.25, 0.5, 0.5])
  assert.equal(readFileSync(join(cwd, 'runs.log'), 'utf8').trim().split('\n').length, 1)

  // Exporting frame 3 hits the exact cache produced by explain (zero additional producer runs).
  studio('export', 'sim.ts', '--frame', '3', '-o', 'f3.png')
  assert.equal(readFileSync(join(cwd, 'runs.log'), 'utf8').trim().split('\n').length, 1)
  const center = (buf) => {
    const off = (48 * 128 + 64) * 3
    return [buf[off], buf[off + 1], buf[off + 2]]
  }
  const pxBefore = center(rgb('f3.png'))
  assert.ok(pxBefore[0] > 60, `stateful accumulation with warmup should raise red: ${pxBefore}`)
  assert.ok(Math.abs(pxBefore[2] - 30) <= 10, `palette.txt blue channel should land near 30: ${pxBefore}`)

  // Editing an extra dependency file invalidates cache and re-runs the producer.
  writeFileSync(join(cwd, 'palette.txt'), '95\n')
  studio('export', 'sim.ts', '--frame', '3', '-o', 'f3-updated.png')
  const pxAfter = center(rgb('f3-updated.png'))
  assert.ok(pxAfter[2] > 80, `updated dependency file must invalidate producer cache: ${pxAfter}`)

  // Full export + pack freezes the producer into assets/ so packed film runs without engine.mjs!
  const done = JSON.parse(studio('export', 'sim.ts', '--strict', '-o', 'sim.mp4', '--json').trim().split('\n').at(-1))
  assert.equal(done.event, 'done')
  assert.equal(count('sim.mp4'), 8)

  const packed = JSON.parse(studio('pack', 'sim.ts', '-o', 'packed', '--json'))
  assert.equal(JSON.parse(studio('verify', 'packed', '--json')).passed, true)
  const packedFilm = JSON.parse(readFileSync(packed.output, 'utf8'))
  assert.equal(packedFilm.scenes[0].stage.surfaces[0].textures[0].producer, undefined)
  assert.ok(packedFilm.scenes[0].stage.surfaces[0].textures[0].src.startsWith('assets/'))
  assert.equal(existsSync(join(cwd, 'packed', packedFilm.scenes[0].stage.surfaces[0].textures[0].src)), true)

  // MCP without --allow-scripts must refuse to execute a JSON film containing a producer!
  const rawFilm = JSON.parse(
    spawnSync(process.execPath, ['-e', `import('./sim.ts').then(m => console.log(JSON.stringify(m.default)))`], {
      cwd,
      encoding: 'utf8',
    }).stdout,
  )
  writeFileSync(join(cwd, 'raw-producer.json'), JSON.stringify(rawFilm))
  const rpc = [
    JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: { protocolVersion: '2026-07-28' } }),
    JSON.stringify({
      jsonrpc: '2.0',
      id: 2,
      method: 'tools/call',
      params: { name: 'studio_frame', arguments: { path: 'raw-producer.json', frame: 0 } },
    }),
  ].join('\n')
  const mcp = spawnSync(binary, ['mcp', '--root', cwd], { input: rpc + '\n', encoding: 'utf8', timeout: 20000 })
  const toolResp = JSON.parse(mcp.stdout.trim().split('\n').at(-1))
  assert.equal(toolResp.result.isError, true)
  assert.equal(JSON.parse(toolResp.result.content[0].text).code, 'untrusted_script')
})

test('studio pipe accepts linear rgba16f HDR streams with optical DoF and QC', (t) => {
  const { cwd, count } = project(t)
  const w = 160
  const h = 96
  const frames = 6
  const totalBytes = frames * w * h * 8
  const raw = Buffer.alloc(totalBytes)
  const hi = f32ToF16(2.5)
  const zero = f32ToF16(0.0)
  const coc = f32ToF16(10.0)
  let off = 0
  for (let f = 0; f < frames; f++) {
    for (let y = 0; y < h; y++) {
      for (let x = 0; x < w; x++) {
        const inside = x >= 60 && x < 100 && y >= 30 && y < 66
        raw.writeUInt16LE(inside ? hi : zero, off)
        raw.writeUInt16LE(inside ? hi : zero, off + 2)
        raw.writeUInt16LE(inside ? hi : zero, off + 4)
        raw.writeUInt16LE(coc, off + 6)
        off += 8
      }
    }
  }
  const out = join(cwd, 'hdr.mp4')
  const res = spawnSync(
    binary,
    [
      'pipe',
      '--width',
      String(w),
      '--height',
      String(h),
      '--fps',
      '10',
      '--pixel-format',
      'rgba16f',
      '--dof',
      '--tone',
      'film',
      '--halation',
      '0.35',
      '--qc',
      '-o',
      out,
    ],
    { cwd, input: raw, encoding: 'utf8', timeout: 30000 },
  )
  assert.equal(res.status, 0, res.stderr)
  assert.equal(count(out), frames)
})

test('external rgba16f producer with optical DoF runs inside a director film', (t) => {
  const { cwd, studio, count } = project(t)
  copyAuthor(cwd)
  writeFileSync(
    join(cwd, 'hdr-engine.mjs'),
    `
import { readFileSync } from 'node:fs'

function f32ToF16(val) {
  const buf = new ArrayBuffer(4)
  new Float32Array(buf)[0] = val
  const bits = new Uint32Array(buf)[0]
  const sign = (bits >>> 16) & 0x8000
  const exp = ((bits >>> 23) & 0xff) - 127 + 15
  const mant = bits & 0x007fffff
  if (exp <= 0) return sign
  if (exp >= 31) return sign | 0x7c00
  return sign | (exp << 10) | (mant >>> 13)
}

const req = JSON.parse(readFileSync(process.env.STUDIO_REQUEST, 'utf8'))
const hi = f32ToF16(2.2)
const lo = f32ToF16(0.1)
const coc = f32ToF16(8.0)
for (const f of req.frames) {
  if (f.index < req.emit_from || f.index >= req.emit_to) continue
  const buf = Buffer.alloc(req.width * req.height * 8)
  let off = 0
  for (let y = 0; y < req.height; y++) {
    for (let x = 0; x < req.width; x++) {
      const inside = x >= 40 && x < 88 && y >= 24 && y < 72
      buf.writeUInt16LE(inside ? hi : lo, off)
      buf.writeUInt16LE(inside ? hi : lo, off + 2)
      buf.writeUInt16LE(inside ? hi : lo, off + 4)
      buf.writeUInt16LE(coc, off + 6)
      off += 8
    }
  }
  process.stdout.write(buf)
}
`,
  )
  writeFileSync(
    join(cwd, 'hdr.ts'),
    `
import { direct } from './director.ts'

const film = direct({ width: 128, height: 96, fps: 20, style: 'documentary' })
film.scene('hdr', ({ producer, camera, hold }) => {
  const sim = producer('HdrCloud', {
    src: 'hdr-engine.mjs',
    resolution: [128, 96],
    pixelFormat: 'rgba16f',
    dof: true,
    tone: 'film',
    halation: 0.3,
  })
  camera.frame(sim)
  hold(0.3)
})
export default film
`,
  )
  const done = JSON.parse(
    studio('export', 'hdr.ts', '--strict', '-o', 'hdr-film.mp4', '--json').trim().split('\n').at(-1),
  )
  assert.equal(done.event, 'done')
  assert.equal(count('hdr-film.mp4'), 6)
})

test('warm daemon caches GPU and TypeScript worker across calls, invalidates on edits, and handles concurrency', async (t) => {
  const { cwd, studio, rgb } = project(t)
  copyAuthor(cwd)
  const wgsl = join(cwd, 'shade.wgsl')
  const writeShader = (r, g, b) =>
    writeFileSync(
      wgsl,
      `
@fragment fn fs_main(@location(0) _uv: vec2<f32>) -> @location(0) vec4<f32> {
  return vec4<f32>(${r}, ${g}, ${b}, 0.0);
}
`,
    )
  writeShader('0.85', '0.10', '0.10')
  const filmFile = join(cwd, 'live.ts')
  const writeFilm = (sec) =>
    writeFileSync(
      filmFile,
      `
import { direct } from './director.ts'
const film = direct({ width: 128, height: 96, fps: 24, style: 'precision' })
film.scene('live', ({ shader, hold }) => {
  shader('shade.wgsl')
  hold(${sec})
})
export default film
`,
    )
  writeFilm(1.0)

  studio('export', 'live.ts', '--frame', '0', '-o', 'red.png')
  const red = rgb('red.png')
  assert.ok(red[0] > 180 && red[2] < 100, `expected red still, got ${red}`)

  const status = JSON.parse(studio('daemon', 'status', '--json'))
  assert.equal(status.running, true)
  assert.equal(status.gpu_warm, true)
  assert.equal(status.worker_warm, true)
  assert.ok(status.cached_stages >= 1)

  // Editing the WGSL shader on disk must invalidate the warm GPU StageEngine cache.
  writeShader('0.10', '0.10', '0.85')
  const future = new Date(Date.now() + 2000)
  utimesSync(wgsl, future, future)
  studio('export', 'live.ts', '--frame', '0', '-o', 'blue.png')
  const blue = rgb('blue.png')
  assert.ok(blue[2] > 180 && blue[0] < 100, `expected blue still after WGSL edit, got ${blue}`)

  // Editing the TypeScript film must bust the warm Node ESM import cache.
  writeFilm(2.0)
  const inspected = JSON.parse(studio('inspect', 'live.ts', '--json'))
  assert.equal(inspected.frames, 48)

  // Concurrent requests against the same warm daemon must all succeed without deadlock.
  const parallelOut = await Promise.all([
    execFileAsync(binary, ['inspect', 'live.ts', '--json'], { cwd }),
    execFileAsync(binary, ['explain', 'live.ts', '--frame', '4', '--json'], { cwd }),
    execFileAsync(binary, ['export', 'live.ts', '--frame', '2', '-o', 'par1.png'], { cwd }),
    execFileAsync(binary, ['export', 'live.ts', '--frame', '3', '-o', 'par2.png'], { cwd }),
  ])
  assert.equal(JSON.parse(parallelOut[0].stdout).frames, 48)
  assert.equal(JSON.parse(parallelOut[1].stdout).absolute_frame, 4)
  assert.ok(existsSync(join(cwd, 'par1.png')))
  assert.ok(existsSync(join(cwd, 'par2.png')))

  // STUDIO_NO_DAEMON=1 bypasses the daemon cleanly and matches output.
  const directRes = spawnSync(binary, ['export', 'live.ts', '--frame', '0', '-o', 'direct.png'], {
    cwd,
    env: { ...process.env, STUDIO_NO_DAEMON: '1' },
    encoding: 'utf8',
  })
  assert.equal(directRes.status, 0, directRes.stderr)
  assert.deepEqual(rgb('direct.png'), blue)
})
