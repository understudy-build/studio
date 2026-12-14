// Pluggable external frame producer protocol for adaptive WebGL, WebGPU, or simulation engines.
// Studio evaluates its exact camera, timeline, marks, and custom parameter tracks, passes them
// to the producer via STUDIO_REQUEST (and stdin), caches the output in .studio/, and forwards
// optional per-frame projected subject bounds to studio explain.
import { spawn } from 'node:child_process'
import { existsSync, mkdirSync, readFileSync, rmSync, statSync, writeFileSync } from 'node:fs'
import { createConnection } from 'node:net'
import { dirname, join } from 'node:path'
import { deflateSync } from 'node:zlib'
import { atomic, cachedFile, check, fail, frameCount, hash, identity, intact } from './files.mjs'

const ALLOWED_KEYS = [
  'command',
  'files',
  'resolution',
  'stateful',
  'warmup_frames',
  'pixel_format',
  'dof',
  'tone',
  'halation',
  'params',
]

const PNG_SIG = Buffer.from([137, 80, 78, 71, 13, 10, 26, 10])
const CRC_TABLE = new Uint32Array(256)
for (let n = 0; n < 256; n++) {
  let c = n
  for (let k = 0; k < 8; k++) c = (c & 1) ? 0xedb88320 ^ (c >>> 1) : c >>> 1
  CRC_TABLE[n] = c >>> 0
}

function crc32(buf) {
  let c = 0xffffffff
  for (let i = 0; i < buf.length; i++) c = CRC_TABLE[(c ^ buf[i]) & 0xff] ^ (c >>> 8)
  return (c ^ 0xffffffff) >>> 0
}

function pngChunk(type, data) {
  const len = Buffer.alloc(4)
  len.writeUInt32BE(data.length, 0)
  const tag = Buffer.from(type, 'ascii')
  const crc = Buffer.alloc(4)
  crc.writeUInt32BE(crc32(Buffer.concat([tag, data])), 0)
  return Buffer.concat([len, tag, data, crc])
}

function encodeRgbaPng(width, height, rgba) {
  const ihdr = Buffer.alloc(13)
  ihdr.writeUInt32BE(width, 0)
  ihdr.writeUInt32BE(height, 4)
  ihdr[8] = 8 // bit depth
  ihdr[9] = 6 // RGBA
  const row = width * 4
  const raw = Buffer.alloc((row + 1) * height)
  if (rgba) {
    for (let y = 0; y < height; y++) {
      rgba.copy(raw, y * (row + 1) + 1, y * row, (y + 1) * row)
    }
  }
  const idat = deflateSync(raw, { level: 1 })
  return Buffer.concat([PNG_SIG, pngChunk('IHDR', ihdr), pngChunk('IDAT', idat), pngChunk('IEND', Buffer.alloc(0))])
}

function easeInOutCubic(t) {
  const x = Math.max(0, Math.min(1, t))
  return x < 0.5 ? 4 * x * x * x : 1 - (-2 * x + 2) ** 3 / 2
}

function evalKeys(keys, t) {
  if (t <= keys[0][0]) return keys[0][1]
  const last = keys[keys.length - 1]
  if (t >= last[0]) return last[1]
  let lo = 0
  let hi = keys.length - 1
  while (lo + 1 < hi) {
    const mid = (lo + hi) >> 1
    if (keys[mid][0] <= t) lo = mid
    else hi = mid
  }
  const [t0, v0] = keys[lo]
  const [t1, v1] = keys[lo + 1]
  const span = t1 - t0
  const k = span > 0 ? easeInOutCubic((t - t0) / span) : 1
  return v0 + (v1 - v0) * k
}

function evalSamples(frames, index, stageFps, sampleFps) {
  if (!frames.length) return 0
  if (sampleFps == null || Math.abs(sampleFps - stageFps) < 1e-4) {
    return frames[Math.min(Math.max(0, index), frames.length - 1)]
  }
  const pos = (index / stageFps) * sampleFps
  if (pos <= 0) return frames[0]
  if (pos >= frames.length - 1) return frames[frames.length - 1]
  const i = Math.floor(pos)
  const f = pos - i
  return frames[i] + (frames[i + 1] - frames[i]) * f
}

export function evalTrack(track, frame, fps, fallback = 0) {
  if (track === undefined) return fallback
  if (typeof track === 'number') return track
  if (Array.isArray(track)) {
    if (!track.length) return fallback
    if (Array.isArray(track[0])) return evalKeys(track, frame / fps)
    return evalSamples(track, frame, fps, null)
  }
  if (track && typeof track === 'object' && Array.isArray(track.frames)) {
    return evalSamples(track.frames, frame, fps, track.fps ?? null)
  }
  return fallback
}

function cross(a, b) {
  return [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

function normalize(a) {
  const len = Math.max(1e-12, Math.hypot(a[0], a[1], a[2]))
  return [a[0] / len, a[1] / len, a[2] / len]
}

// Matches crates/stage/src/lib.rs Stage::build_view exactly.
export function evalCamera(stage, frame, width, height) {
  const c = stage.camera
  const fps = stage.fps
  const target = [0, 1, 2].map((i) => evalTrack(c.target[i], frame, fps, 0))
  const distance = Math.max(1e-3, evalTrack(c.distance, frame, fps, 5))
  const el = (evalTrack(c.elevation_deg, frame, fps, 0) * Math.PI) / 180
  const az = (evalTrack(c.azimuth_deg, frame, fps, 0) * Math.PI) / 180
  const roll = (evalTrack(c.roll_deg, frame, fps, 0) * Math.PI) / 180
  const focalMm = Math.max(1.0, evalTrack(c.focal_mm, frame, fps, 35))
  const aperture = Math.max(0.0, evalTrack(c.aperture, frame, fps, 0))
  const maxBlurPx = c.max_blur_px ?? 24.0

  const offset = [
    distance * Math.cos(el) * Math.sin(az),
    distance * Math.sin(el),
    distance * Math.cos(el) * Math.cos(az),
  ]
  const position = [target[0] + offset[0], target[1] + offset[1], target[2] + offset[2]]
  const forward = normalize([-offset[0], -offset[1], -offset[2]])
  const right0 = normalize(cross(forward, [0, 1, 0]))
  const up0 = cross(right0, forward)
  const sinR = Math.sin(roll)
  const cosR = Math.cos(roll)
  const right = [
    right0[0] * cosR + up0[0] * sinR,
    right0[1] * cosR + up0[1] * sinR,
    right0[2] * cosR + up0[2] * sinR,
  ]
  const up = [
    -right0[0] * sinR + up0[0] * cosR,
    -right0[1] * sinR + up0[1] * cosR,
    -right0[2] * sinR + up0[2] * cosR,
  ]
  const tanHalfVfov = 10.125 / focalMm
  const poolRadius = stage.pool ? Math.max(1e-3, evalTrack(stage.pool.radius, frame, fps, 0)) : null
  return {
    position,
    target,
    right,
    up,
    forward,
    fov_y_rad: 2 * Math.atan(tanHalfVfov),
    tan_half_vfov: tanHalfVfov,
    aspect: width / height,
    near: Math.max(0.02, distance * 0.05),
    far: distance * 6.0 + 60.0,
    focus: distance,
    aperture,
    coc_scale: aperture * height,
    max_blur_px: maxBlurPx,
    ...(poolRadius != null ? { pool: { center: target, radius: poolRadius } } : {}),
  }
}

function validateProducer(entry, stage) {
  const p = entry.producer
  check(
    p && typeof p === 'object' && !Array.isArray(p) && Object.keys(p).every((k) => ALLOWED_KEYS.includes(k)),
    'Invalid producer configuration',
  )
  check(existsSync(entry.src) && statSync(entry.src).isFile(), 'Producer source not found: ' + entry.src)
  if (p.command !== undefined) {
    check(
      Array.isArray(p.command) &&
        p.command.length > 0 &&
        p.command.every((arg) => typeof arg === 'string' && arg.length > 0 && !/[\0\n\r]/.test(arg)),
      'producer.command must be a non-empty array of strings',
    )
  }
  if (p.files !== undefined) {
    check(
      Array.isArray(p.files) && p.files.every((f) => typeof f === 'string' && existsSync(f)),
      'producer.files must reference existing files',
    )
  }
  const [width, height] = p.resolution ?? [stage.width, stage.height]
  check(
    Number.isInteger(width) &&
      Number.isInteger(height) &&
      width >= 64 &&
      height >= 64 &&
      width <= 8192 &&
      height <= 8192 &&
      width * height <= 36e6,
    'producer.resolution must be 64..8192 and at most 36 megapixels',
  )
  const stateful = p.stateful ?? false
  check(typeof stateful === 'boolean', 'producer.stateful must be a boolean')
  const warmupFrames = p.warmup_frames ?? 0
  check(
    Number.isInteger(warmupFrames) && warmupFrames >= 0 && warmupFrames <= 4096,
    'producer.warmup_frames must be an integer in 0..4096',
  )
  const pixelFormat = p.pixel_format ?? 'rgba8'
  check(
    pixelFormat === 'rgba8' || pixelFormat === 'rgba16f',
    'producer.pixel_format must be rgba8 or rgba16f',
  )
  const dof = p.dof ?? false
  check(typeof dof === 'boolean', 'producer.dof must be a boolean')
  if (dof) check(pixelFormat === 'rgba16f', 'producer.dof requires pixel_format "rgba16f"')
  const tone = p.tone ?? 'neutral'
  check(tone === 'neutral' || tone === 'film', 'producer.tone must be neutral or film')
  const halation = p.halation ?? 0
  check(typeof halation === 'number' && Number.isFinite(halation) && halation >= 0, 'Invalid producer.halation')
  if (p.params !== undefined) {
    check(
      p.params && typeof p.params === 'object' && !Array.isArray(p.params),
      'producer.params must be an object mapping names to tracks',
    )
  }
  const defaultCommand = /\.(m?js|cjs|ts)$/i.test(entry.src) ? [process.execPath, entry.src] : [entry.src]
  return {
    command: p.command ?? defaultCommand,
    files: p.files ?? [],
    width,
    height,
    stateful,
    warmupFrames,
    pixelFormat,
    dof,
    tone,
    halation,
    params: p.params ?? {},
  }
}

function selectRange(entry, { stage, frame, range, totalFrames }) {
  const all = { emitFrom: 0, emitTo: totalFrames, still: false }
  if (entry.edit !== undefined || entry.start_sec || totalFrames === 1) return all
  if (!Number.isFinite(entry.from ?? 0) || (entry.from ?? 0) < 0) return all
  const start = Math.fround(entry.from ?? 0)
  function localIndex(n) {
    const time = Math.fround(n / stage.fps)
    const local = Math.max(0, Math.fround(time - start))
    return Math.min(totalFrames - 1, Math.round(Math.fround(local * stage.fps)))
  }
  if (frame != null) {
    const idx = localIndex(frame)
    return { emitFrom: idx, emitTo: idx + 1, still: true }
  }
  if (range) return { emitFrom: localIndex(range.from), emitTo: localIndex(range.to - 1) + 1, still: false }
  return all
}

function validateRegions(raw) {
  if (!raw || typeof raw !== 'object' || Array.isArray(raw)) return null
  const clean = {}
  for (const [frameKey, map] of Object.entries(raw)) {
    if (!/^\d+$/.test(frameKey) || !map || typeof map !== 'object' || Array.isArray(map)) continue
    const frameRegions = {}
    for (const [name, box] of Object.entries(map)) {
      if (
        Array.isArray(box) &&
        box.length === 4 &&
        box.every((n) => typeof n === 'number' && Number.isFinite(n))
      ) {
        frameRegions[name] = box
      }
    }
    if (Object.keys(frameRegions).length) clean[frameKey] = frameRegions
  }
  return Object.keys(clean).length ? clean : null
}

function buildFrames(stage, config, simFrom, simTo) {
  const paramEntries = Object.entries(config.params)
  const frames = new Array(simTo - simFrom)
  const dt = 1 / stage.fps
  for (let i = simFrom; i < simTo; i++) {
    const evaluatedParams = {}
    for (const [k, track] of paramEntries) {
      evaluatedParams[k] = evalTrack(track, i, stage.fps, 0)
    }
    frames[i - simFrom] = {
      index: i,
      time: i * dt,
      dt,
      camera: evalCamera(stage, i, config.width, config.height),
      params: evaluatedParams,
    }
  }
  return frames
}

async function captureProducerRaw({ config, requestJson, requestPath, regionsPath, cwd, bpp }) {
  const expectedBytes = config.width * config.height * bpp
  writeFileSync(requestPath, requestJson)
  const [bin, ...args] = config.command
  const child = spawn(bin, args, {
    cwd,
    env: { ...process.env, STUDIO_REQUEST: requestPath, STUDIO_REGIONS: regionsPath },
    stdio: ['pipe', 'pipe', 'pipe'],
  })
  let err = ''
  child.stderr.on('data', (d) => {
    err += d
  })
  const chunks = []
  let seen = 0
  let overflow = false
  child.stdout.on('data', (chunk) => {
    seen += chunk.length
    if (seen > expectedBytes) {
      overflow = true
      child.kill()
      return
    }
    chunks.push(chunk)
  })
  child.stdin.on('error', () => {})
  child.stdin.end(requestJson)
  const code = await new Promise((resolve) => {
    child.on('error', (e) => {
      err = e.message
      resolve(1)
    })
    child.on('close', resolve)
  })
  if (overflow) fail(`Producer wrote more bytes than expected (> ${expectedBytes})`, { code: 'producer_failed' })
  if (code !== 0) fail('Producer failed: ' + (err.trim() || `exit ${code}`), { code: 'producer_failed' })
  if (seen !== expectedBytes) {
    fail(`Producer emitted ${seen} bytes, expected ${expectedBytes}`, { code: 'producer_failed' })
  }
  return chunks.length === 1 ? chunks[0] : Buffer.concat(chunks, expectedBytes)
}

async function runProducerToPng({ config, requestJson, requestPath, regionsPath, cwd, target }) {
  const rgba = await captureProducerRaw({ config, requestJson, requestPath, regionsPath, cwd, bpp: 4 })
  writeFileSync(target, encodeRgbaPng(config.width, config.height, rgba))
}

function daemonPipe(args, cwd) {
  const sock = process.env.STUDIO_DAEMON_SOCK
  return new Promise((resolve, reject) => {
    const conn = createConnection(sock)
    let buf = ''
    conn.on('error', reject)
    conn.on('connect', () => {
      conn.write(
        JSON.stringify({
          cwd,
          args: args.map(String),
          studio_cache: process.env.STUDIO_CACHE ?? null,
          from_worker: true,
        }) + '\n',
      )
    })
    conn.on('data', (chunk) => {
      buf += chunk.toString('utf8')
      const nl = buf.indexOf('\n')
      if (nl !== -1) {
        conn.end()
        try {
          resolve(JSON.parse(buf.slice(0, nl)))
        } catch (err) {
          reject(err)
        }
      }
    })
  })
}

async function runProducerToDaemonPipeStill({ config, requestJson, requestPath, regionsPath, cwd, fps, target }) {
  const bpp = config.pixelFormat === 'rgba16f' ? 8 : 4
  const raw = await captureProducerRaw({ config, requestJson, requestPath, regionsPath, cwd, bpp })
  const rawPath = requestPath + '.raw'
  writeFileSync(rawPath, raw)
  try {
    const pipeArgs = [
      'pipe',
      '--input-raw',
      rawPath,
      '--width',
      String(config.width),
      '--height',
      String(config.height),
      '--fps',
      String(fps),
      '--pixel-format',
      config.pixelFormat,
      '--tone',
      config.tone,
      '--halation',
      String(config.halation),
      '--out',
      target,
    ]
    if (config.dof) pipeArgs.push('--dof')
    const resp = await daemonPipe(pipeArgs, cwd)
    check(resp.code === 0, 'Producer encoder failed: ' + (resp.stderr?.trim() || `exit ${resp.code}`))
  } finally {
    rmSync(rawPath, { force: true })
  }
}

async function runProducerToSink({
  config,
  requestJson,
  requestPath,
  regionsPath,
  cwd,
  still,
  emitFrom,
  emitTo,
  fps,
  target,
  directPipe = null,
}) {
  const count = emitTo - emitFrom
  const bpp = config.pixelFormat === 'rgba16f' ? 8 : 4
  const expectedBytes = count * config.width * config.height * bpp
  writeFileSync(requestPath, requestJson)

  const [bin, ...args] = config.command
  const child = spawn(bin, args, {
    cwd,
    env: {
      ...process.env,
      STUDIO_REQUEST: requestPath,
      STUDIO_REGIONS: regionsPath,
    },
    stdio: ['pipe', 'pipe', 'pipe'],
  })

  let producerErr = ''
  child.stderr.on('data', (d) => {
    producerErr += d
  })
  const stderrDone = new Promise((resolve) => {
    child.stderr.on('end', resolve)
    child.stderr.on('close', resolve)
  })
  const childDone = new Promise((resolve) => {
    child.on('error', (e) => {
      producerErr = e.message
      resolve(1)
    })
    child.on('exit', (code) => resolve(code ?? 1))
  })
  child.stdin.on('error', () => {})
  child.stdin.end(requestJson)

  let sink
  let sinkErr = ''
  const usePipe = directPipe || config.pixelFormat === 'rgba16f'
  if (usePipe) {
    const studioBin = process.env.STUDIO_BIN
    check(studioBin, 'STUDIO_BIN is required for GPU pipe producers')
    const encoder = directPipe?.encoder ?? (process.platform === 'darwin' ? 'videotoolbox' : 'x264')
    const preset = directPipe?.preset ?? 'veryfast'
    const crf = directPipe?.crf ?? 14
    const pipeArgs = [
      'pipe',
      '--width',
      String(config.width),
      '--height',
      String(config.height),
      '--fps',
      String(fps),
      '--pixel-format',
      config.pixelFormat,
      '--tone',
      config.tone,
      '--halation',
      String(config.halation),
      '--encoder',
      encoder,
      '--preset',
      preset,
      '--crf',
      String(crf),
      '--out',
      target,
    ]
    if (!still) pipeArgs.push('--expected-frames', String(count))
    if (config.dof) pipeArgs.push('--dof')
    // Hand producer stdout fd straight to studio pipe stdin fd and release parent's copy.
    sink = spawn(studioBin, pipeArgs, { stdio: [child.stdout, 'ignore', 'pipe'] })
    child.stdout.destroy()
  } else {
    const timing =
      emitFrom && !still ? ['-vf', `setpts='if(eq(N,0),0,N+${emitFrom})'`, '-fps_mode', 'passthrough'] : []
    sink = spawn(
      'ffmpeg',
      [
        '-v',
        'error',
        '-nostdin',
        '-f',
        'rawvideo',
        '-pix_fmt',
        'rgba',
        '-s',
        `${config.width}x${config.height}`,
        '-framerate',
        String(fps),
        '-i',
        'pipe:0',
        ...timing,
        '-c:v',
        'utvideo',
        '-pix_fmt',
        'rgba',
        target,
      ],
      { stdio: ['pipe', 'ignore', 'pipe'] },
    )
  }

  sink.stderr.on('data', (d) => {
    sinkErr += d
  })
  const sinkDone = new Promise((resolve) => {
    sink.on('error', (e) => {
      sinkErr = e.message
      resolve(1)
    })
    sink.on('close', resolve)
  })

  if (usePipe) {
    try {
      const [childCode, sinkCode] = await Promise.all([childDone, sinkDone, stderrDone])
      check(childCode === 0, 'Producer failed: ' + (producerErr.trim() || `exit ${childCode}`))
      check(sinkCode === 0, 'Producer encoder failed: ' + (sinkErr.trim() || `exit ${sinkCode}`))
    } catch (e) {
      if (child.exitCode === null) child.kill()
      if (sink.exitCode === null) sink.kill()
      const [childCode] = await Promise.all([childDone, sinkDone, stderrDone])
      if (childCode !== 0 && producerErr.trim()) {
        fail('Producer failed: ' + producerErr.trim(), { code: 'producer_failed' })
      }
      fail('Producer failed: ' + (e.message || sinkErr.trim()), { code: 'producer_failed' })
    } finally {
      if (child.exitCode === null) child.kill()
      if (sink.exitCode === null) sink.kill()
    }
    return
  }

  let seen = 0
  let byteError = null
  const streamDone = new Promise((resolve, reject) => {
    sink.stdin.on('error', (e) => {
      if (e.code !== 'EPIPE') reject(e)
    })
    child.stdout.on('data', (chunk) => {
      seen += chunk.length
      if (seen > expectedBytes) {
        byteError = new Error(`Producer wrote more bytes than expected (${seen} > ${expectedBytes})`)
        child.kill()
        sink.stdin.destroy()
        reject(byteError)
        return
      }
      if (!sink.stdin.write(chunk)) {
        child.stdout.pause()
        sink.stdin.once('drain', () => child.stdout.resume())
      }
    })
    child.stdout.on('end', () => {
      sink.stdin.end()
      resolve()
    })
    child.stdout.on('error', reject)
  })

  try {
    await streamDone
    const [childCode, sinkCode] = await Promise.all([childDone, sinkDone])
    check(childCode === 0, 'Producer failed: ' + (producerErr.trim() || `exit ${childCode}`))
    check(seen === expectedBytes, `Producer emitted ${seen} bytes, expected ${expectedBytes}`)
    check(sinkCode === 0, 'Producer encoder failed: ' + (sinkErr.trim() || `exit ${sinkCode}`))
  } catch (e) {
    if (child.exitCode === null) child.kill()
    if (sink.exitCode === null) sink.kill()
    const [childCode] = await Promise.all([childDone, sinkDone])
    if (childCode !== 0 && producerErr.trim()) {
      fail('Producer failed: ' + producerErr.trim(), { code: 'producer_failed' })
    }
    fail('Producer failed: ' + ((byteError ?? e).message || sinkErr.trim()), { code: 'producer_failed' })
  } finally {
    if (child.exitCode === null) child.kill()
    if (sink.exitCode === null) sink.kill()
  }
}

async function computeKeys(entry, config, { stage, ctx, scene, totalFrames, emitFrom, emitTo, frames }) {
  const fileDigests = []
  for (const path of [entry.src, ...config.files]) {
    if (!ctx.ids.has(path)) ctx.ids.set(path, identity(path))
    fileDigests.push([path, await ctx.ids.get(path)])
  }
  const base = [
    'producer2',
    config.command,
    fileDigests,
    config.width,
    config.height,
    stage.fps,
    totalFrames,
    config.stateful,
    config.warmupFrames,
    config.pixelFormat,
    config.dof,
    config.tone,
    config.halation,
    scene.marks ?? {},
  ]
  const rangeKey = hash(JSON.stringify([...base, emitFrom, emitTo, frames]))
  let fullKey = rangeKey
  if (emitFrom !== 0 || emitTo !== totalFrames) {
    const allFrames = buildFrames(stage, config, 0, totalFrames)
    fullKey = hash(JSON.stringify([...base, 0, totalFrames, allFrames]))
  }
  return { rangeKey, fullKey }
}

async function bake(entry, surfaceName, { stage, ctx, scene, frame, metadata, range }) {
  const config = validateProducer(entry, stage)
  if (ctx.root && !ctx.allow_scripts) {
    fail('External producers require --allow-scripts in MCP mode.', { code: 'untrusted_script' })
  }
  const totalFrames = frameCount(stage)
  const { emitFrom, emitTo, still } = selectRange(entry, { stage, frame, range, totalFrames })
  const simFrom = config.stateful ? 0 : emitFrom
  const simTo = emitTo
  const frames = buildFrames(stage, config, simFrom, simTo)

  const { rangeKey, fullKey } = await computeKeys(entry, config, {
    stage,
    ctx,
    scene,
    totalFrames,
    emitFrom,
    emitTo,
    frames,
  })
  const fullExt = config.pixelFormat === 'rgba16f' ? '.mp4' : '.mkv'
  const fullCachedPath = join(ctx.cache, fullKey + fullExt)
  const fullRegionsCache = fullCachedPath + '.regions.json'

  // Reuse an intact full-scene producer render for stills, excerpts, or inspect without re-running!
  if ((emitFrom !== 0 || emitTo !== totalFrames || metadata) && (await intact(fullCachedPath))) {
    const regions = existsSync(fullRegionsCache)
      ? validateRegions(JSON.parse(readFileSync(fullRegionsCache, 'utf8')))
      : null
    return { path: fullCachedPath, regions }
  }

  const ext = still ? '.png' : fullExt
  const cachedPath = join(ctx.cache, rangeKey + ext)
  const regionsCache = cachedPath + '.regions.json'

  // Metadata-only probe (studio inspect / report-only scan): write a 1 ms in-memory PNG stub.
  if (metadata && frame == null) {
    if (await intact(cachedPath)) {
      const regions = existsSync(regionsCache)
        ? validateRegions(JSON.parse(readFileSync(regionsCache, 'utf8')))
        : null
      return { path: cachedPath, regions }
    }
    const stub = join(ctx.temp, `producer-stub-${rangeKey.slice(0, 12)}.png`)
    mkdirSync(dirname(stub), { recursive: true })
    writeFileSync(stub, encodeRgbaPng(config.width, config.height, null))
    return { path: stub, regions: null }
  }

  const requestPath = join(ctx.temp, `producer-req-${rangeKey.slice(0, 12)}.json`)
  const regionsPath = join(ctx.temp, `producer-regions-${rangeKey.slice(0, 12)}.json`)
  const request = {
    version: 1,
    scene: scene.name,
    surface: surfaceName,
    src: entry.src,
    width: config.width,
    height: config.height,
    fps: stage.fps,
    total_frames: totalFrames,
    from: simFrom,
    to: simTo,
    emit_from: emitFrom,
    emit_to: emitTo,
    stateful: config.stateful,
    warmup_frames: config.warmupFrames,
    pixel_format: config.pixelFormat,
    marks: scene.marks ?? {},
    regions_out: regionsPath,
    frames,
  }
  const requestJson = JSON.stringify(request)

  await cachedFile(cachedPath, async (target) => {
    if (still && config.pixelFormat === 'rgba8' && config.tone === 'neutral' && config.halation === 0 && !config.dof) {
      await runProducerToPng({ config, requestJson, requestPath, regionsPath, cwd: ctx.base, target })
    } else if (still && process.env.STUDIO_DAEMON_SOCK) {
      await runProducerToDaemonPipeStill({
        config,
        requestJson,
        requestPath,
        regionsPath,
        cwd: ctx.base,
        fps: stage.fps,
        target,
      })
    } else {
      await runProducerToSink({
        config,
        requestJson,
        requestPath,
        regionsPath,
        cwd: ctx.base,
        still,
        emitFrom,
        emitTo,
        fps: stage.fps,
        target,
      })
    }
    if (existsSync(regionsPath)) {
      const parsed = validateRegions(JSON.parse(readFileSync(regionsPath, 'utf8')))
      if (parsed) atomic(regionsCache, JSON.stringify(parsed))
    }
  })

  const regions = existsSync(regionsCache)
    ? validateRegions(JSON.parse(readFileSync(regionsCache, 'utf8')))
    : null
  return { path: cachedPath, regions }
}

function isConstZero(track) {
  if (track === undefined || track === 0) return true
  if (Array.isArray(track)) {
    return track.every((v) => (Array.isArray(v) ? v[1] === 0 : v === 0))
  }
  return false
}

function isConstVal(track, expected) {
  if (track === expected) return true
  if (Array.isArray(track)) {
    return track.every((v) => (Array.isArray(v) ? Math.abs(v[1] - expected) < 1e-4 : Math.abs(v - expected) < 1e-4))
  }
  return false
}

// True when a scene is a single full-frame head-on producer surface with no overlays, shader,
// edits, wipes, stage blur, or rotation — allowing direct producer -> studio pipe with zero
// intermediate encode/decode round-trip.
export function canDirectPipe(stage) {
  if (stage.shader || (stage.overlay && stage.overlay.length > 0)) return false
  if (stage.surfaces.length !== 1) return false
  const surface = stage.surfaces[0]
  if (!surface.textures || surface.textures.length !== 1) return false
  const tex = surface.textures[0]
  if (!tex.producer || tex.from || tex.edit || tex.start_sec || tex.wipe || tex.detail) return false
  if ((surface.corner_radius ?? 0) !== 0 || !isConstZero(surface.feather) || !isConstVal(surface.opacity ?? 1, 1)) {
    return false
  }
  if (!surface.rotation_deg?.every(isConstZero)) return false
  const [resW, resH] = tex.producer.resolution ?? [stage.width, stage.height]
  if (resW !== stage.width || resH !== stage.height) return false
  const total = frameCount(stage)
  const [sw, sh] = surface.size
  // Verify every frame's camera looks straight at the surface center and fits it edge-to-edge.
  for (let f = 0; f < total; f++) {
    const cam = evalCamera(stage, f, stage.width, stage.height)
    if (cam.aperture > 0) return false
    if (Math.abs(cam.forward[0]) > 1e-4 || Math.abs(cam.forward[1]) > 1e-4 || cam.forward[2] > -0.9999) {
      return false
    }
    if (Math.abs(cam.right[0] - 1) > 1e-4 || Math.abs(cam.up[1] - 1) > 1e-4) return false
    const px = evalTrack(surface.position[0], f, stage.fps, 0)
    const py = evalTrack(surface.position[1], f, stage.fps, 0)
    const pz = evalTrack(surface.position[2], f, stage.fps, 0)
    const z = cam.position[2] - pz
    if (z <= 0 || Math.abs(cam.position[0] - px) > 1e-3 || Math.abs(cam.position[1] - py) > 1e-3) {
      return false
    }
    const visH = 2 * z * cam.tan_half_vfov
    const visW = visH * cam.aspect
    if (Math.abs(visW - sw) / sw > 2e-3 || Math.abs(visH - sh) / sh > 2e-3) return false
  }
  return true
}

// Streams a single full-frame producer scene directly into `studio pipe` -> target (.png or .mp4),
// eliminating intermediate lossless encoding, hashing, decoding, and StageEngine quad compositing.
export async function renderDirectPipe(scene, { ctx, frame = null, range = null, target, encode = null }) {
  const stage = scene.stage
  const surface = stage.surfaces[0]
  const entry = surface.textures[0]
  const config = validateProducer(entry, stage)
  if (ctx.root && !ctx.allow_scripts) {
    fail('External producers require --allow-scripts in MCP mode.', { code: 'untrusted_script' })
  }
  const totalFrames = frameCount(stage)
  const { emitFrom, emitTo, still } = selectRange(entry, { stage, frame, range, totalFrames })
  const simFrom = config.stateful ? 0 : emitFrom
  const simTo = emitTo
  const frames = buildFrames(stage, config, simFrom, simTo)
  const tag = hash(JSON.stringify([scene.name, emitFrom, emitTo, target])).slice(0, 12)
  const requestPath = join(ctx.temp, `direct-req-${tag}.json`)
  const regionsPath = join(ctx.temp, `direct-regions-${tag}.json`)
  const requestJson = JSON.stringify({
    version: 1,
    scene: scene.name,
    surface: surface.name,
    src: entry.src,
    width: config.width,
    height: config.height,
    fps: stage.fps,
    total_frames: totalFrames,
    from: simFrom,
    to: simTo,
    emit_from: emitFrom,
    emit_to: emitTo,
    stateful: config.stateful,
    warmup_frames: config.warmupFrames,
    pixel_format: config.pixelFormat,
    marks: scene.marks ?? {},
    regions_out: regionsPath,
    frames,
  })
  if (still && config.pixelFormat === 'rgba8' && config.tone === 'neutral' && config.halation === 0 && !config.dof) {
    await runProducerToPng({ config, requestJson, requestPath, regionsPath, cwd: ctx.base, target })
    return
  }
  if (still && process.env.STUDIO_DAEMON_SOCK) {
    await runProducerToDaemonPipeStill({
      config,
      requestJson,
      requestPath,
      regionsPath,
      cwd: ctx.base,
      fps: stage.fps,
      target,
    })
    return
  }
  await runProducerToSink({
    config,
    requestJson,
    requestPath,
    regionsPath,
    cwd: ctx.base,
    still,
    emitFrom,
    emitTo,
    fps: stage.fps,
    target,
    directPipe: encode ?? { encoder: 'x264', preset: 'medium', crf: 16 },
  })
}

export async function producers(stage, options) {
  const allRegions = {}
  for (const surface of stage.surfaces) {
    for (const texture of surface.textures ?? []) {
      if (!texture.producer) continue
      const { path, regions } = await bake(texture, surface.name, { stage, ...options })
      texture.src = path
      delete texture.producer
      if (regions) allRegions[surface.name] = regions
    }
  }
  return Object.keys(allRegions).length ? allRegions : null
}
