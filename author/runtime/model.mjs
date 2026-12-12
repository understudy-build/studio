// A small OBJ turntable renderer. Resolve one mesh and its lighting before the stage camera
// samples the resulting RGBA stream. No MTL, scripts or external file references are opened.
import { availableParallelism } from 'node:os'
import { on } from 'node:events'
import { Worker, workerData, parentPort } from 'node:worker_threads'
import { spawn } from 'node:child_process'
import { pipeline } from 'node:stream/promises'
import { readFileSync, statSync } from 'node:fs'
import { join } from 'node:path'
import { check, hash, frameCount, cachedFile } from './files.mjs'
const sub = ([a, b, c], [x, y, z]) => [a - x, b - y, c - z]
const cross = ([a, b, c], [x, y, z]) => [b * z - c * y, c * x - a * z, a * y - b * x]
const unit = (xyz) => {
  const length = Math.hypot(...xyz)
  check(length > 1e-10 && Number.isFinite(length), 'Degenerate vertex normal or face in OBJ')
  return xyz.map((x) => x / length)
}
function index(raw, collection) {
  const n = Number(raw),
    i = n < 0 ? collection.length + n : n - 1
  check(Number.isInteger(i) && i >= 0 && i < collection.length, 'Invalid OBJ index ' + raw)
  return i
}
function material(m = {}) {
  check(
    m &&
      typeof m === 'object' &&
      !Array.isArray(m) &&
      Object.keys(m).every((key) => ['color', 'metallic', 'roughness'].includes(key)),
    'Invalid OBJ material',
  )
  const { color = '#e0dfd9', metallic = 0.34, roughness = 0.38 } = m
  check(
    /^#[a-fA-F0-9]{6}$/.test(color) &&
      [metallic, roughness].every((v) => Number.isFinite(v) && v >= 0 && v <= 1),
    'Expected #rrggbb, metallic and roughness in 0..1',
  )
  return {
    rgb: color
      .slice(1)
      .match(/../g)
      .map((v) => (parseInt(v, 16) / 255) ** 2.2),
    metallic,
    roughness,
  }
}
function parse(text, settings) {
  const vertices = [],
    faces = [],
    normals = []
  const supplied = []
  const palette = settings.materials ?? {}
  check(typeof palette === 'object' && !Array.isArray(palette), 'Expected a material palette')
  const paints = new Map(Object.entries(palette).map(([name, value]) => [name, material(value)]))
  const base = material(settings.material)
  let paint = base
  for (const raw of text.split('\n')) {
    const [tag, ...args] = raw.split('#')[0].trim().split(/\s+/)
    if (tag === 'v' || tag === 'vn') {
      const v = args.slice(0, 3).map(Number)
      check(v.length === 3 && v.every(Number.isFinite), 'Invalid OBJ vertex')
      if (tag === 'v') vertices.push(v)
      else {
        supplied.push(normals.length)
        normals.push(unit(v))
      }
    } else if (tag === 'usemtl') {
      const name = args.join(' ')
      paint = paints.get(name) ?? base
    } else if (tag === 'f') {
      check(
        args.length >= 3 && args.length <= 512,
        'OBJ expects triangles or convex faces with up to 512 vertices',
      )
      const points = args.map((arg) => {
        const [v, , vn] = arg.split('/')
        return { v: index(v, vertices), normal: vn ? supplied[index(vn, supplied)] : null }
      })
      // Bisect convex caps. A fan tests the same pixels against dozens of thin triangles.
      const ranges = [[0, points.length - 1]]
      while (ranges.length) {
        const [i, j] = ranges.pop()
        const mid = Math.floor((i + j) / 2)
        if (mid - i > 1) ranges.push([i, mid])
        if (j - mid > 1) ranges.push([mid, j])
        const tri = [points[i], points[mid], points[j]]
        const [a, b, c] = tri.map((p) => vertices[p.v])
        const n = cross(sub(b, a), sub(c, a))
        if (Math.hypot(...n) < 1e-10) continue
        const normal = normals.length
        normals.push(unit(n))
        faces.push({ tri: tri.map((p) => ({ v: p.v, normal: p.normal ?? normal })), paint })
      }
    }
    check(
      vertices.length <= 250000 && faces.length <= 250000 && normals.length <= 500000,
      'OBJ exceeds the 250,000 triangle budget',
    )
  }
  check(faces.length, 'OBJ has no non-degenerate triangles')
  const center = [0, 1, 2].map((i) => {
    let min = Infinity,
      max = -Infinity
    for (const vertex of vertices) {
      min = Math.min(min, vertex[i])
      max = Math.max(max, vertex[i])
    }
    return (min + max) / 2
  })
  const relative = vertices.map((v) => sub(v, center))
  const radius = relative.reduce((r, p) => Math.max(r, Math.hypot(...p)), 0)
  check(Number.isFinite(radius) && radius > 0, 'Invalid model scale')
  return { faces, normals, points: relative.map((p) => p.map((c) => c / radius)) }
}
function rotate(yaw, pitch) {
  const c = Math.cos(yaw),
    s = Math.sin(yaw),
    a = Math.cos(pitch),
    b = Math.sin(pitch)
  return ([x, y, z]) => [c * x + s * z, a * y - b * (-s * x + c * z), b * y + a * (-s * x + c * z)]
}
function light(n, mat) {
  const [x, y, z] = n
  const diffuse =
    0.19 +
    0.62 * Math.max(0, -0.52 * x + 0.71 * y + 0.48 * z) +
    0.27 * Math.max(0, 0.67 * x - 0.26 * y + 0.7 * z)
  const rim = (1 - Math.abs(z)) ** 3
  const spec = (0.28 + mat.metallic * 0.7) * (1 - 0.58 * mat.roughness)
  const power = 5 + 76 * (1 - mat.roughness) ** 2
  const shine =
    spec *
    (Math.max(0, -0.42 * x + 0.39 * y + 0.82 * z) ** power +
      0.87 * Math.max(0, 0.82 * x + 0.1 * y + 0.56 * z) ** power +
      0.17 * rim)
  return mat.rgb.map(
    (v, i) =>
      255 *
      Math.min(1, diffuse * v * (1 - 0.18 * mat.metallic) + shine * [1, 0.97, 0.94][i]) ** (1 / 2.2),
  )
}

// Interpolate radiance in perspective, comparing reciprocal depths per pixel.
function triangle(face, target) {
  const { color, depth, size, points, normals } = target
  const [p, q, r] = face.tri
  const a = points[p.v],
    b = points[q.v],
    c = points[r.v]
  const ux = b.y - c.y,
    uy = c.x - b.x
  const vx = c.y - a.y,
    vy = a.x - c.x
  const det = ux * (a.x - c.x) + uy * (a.y - c.y)
  if (Math.abs(det) < 1e-8) return
  const minX = Math.max(0, Math.ceil(Math.min(a.x, b.x, c.x))),
    maxX = Math.min(size - 1, Math.floor(Math.max(a.x, b.x, c.x)))
  const minY = Math.max(0, Math.ceil(Math.min(a.y, b.y, c.y))),
    maxY = Math.min(size - 1, Math.floor(Math.max(a.y, b.y, c.y)))
  if (minX > maxX || minY > maxY) return

  // With one face normal every pixel has the same lighting. Quantize once, except for
  // values that could round differently after floating point interpolation.
  const rgbA = light(normals[p.normal], face.paint)
  const flat =
    p.normal === q.normal &&
    q.normal === r.normal &&
    rgbA.every((x) => Math.abs(x - Math.round(x)) < 0.5 - 1e-9)
  const rgbB = flat ? rgbA : light(normals[q.normal], face.paint)
  const rgbC = flat ? rgbA : light(normals[r.normal], face.paint)
  const red = Math.round(rgbA[0]),
    green = Math.round(rgbA[1]),
    blue = Math.round(rgbA[2])
  // A diagonal sliver can fill almost none of its bounding box. Restrict each scanline
  // to the span between its three edge planes. Exact coverage is still evaluated below.
  const tolerance = 1e-7
  const edges =
    maxX - minX > 16 && maxY - minY > 4
      ? [
          [ux, uy, 0],
          [vx, vy, 0],
          [-ux - vx, -uy - vy, det],
        ]
          .filter(([x]) => Math.abs(x) > tolerance)
          .map(([x, y, d]) => ({ x, y, d: d + det * tolerance, left: x * det > 0 }))
      : []
  for (let y = minY; y <= maxY; y++) {
    let left = minX,
      rightmost = maxX
    for (const edge of edges) {
      const crossing = c.x - (edge.y * (y - c.y) + edge.d) / edge.x
      if (edge.left) left = Math.max(left, Math.floor(crossing))
      else rightmost = Math.min(rightmost, Math.ceil(crossing))
    }
    const rowU = uy * (y - c.y),
      rowV = vy * (y - c.y)
    for (let x = left; x <= rightmost; x++) {
      const u = (ux * (x - c.x) + rowU) / det
      const v = (vx * (x - c.x) + rowV) / det
      const w = 1 - u - v
      if (Math.min(u, v, w) < -tolerance) continue
      const invZ = u * a.z + v * b.z + w * c.z,
        index = y * size + x
      if (invZ <= depth[index]) continue
      depth[index] = invZ
      const start = index * 4
      if (flat) {
        color[start] = red
        color[start + 1] = green
        color[start + 2] = blue
      } else {
        for (let i = 0; i < 3; i++)
          color[start + i] = Math.round(
            (u * rgbA[i] * a.z + v * rgbB[i] * b.z + w * rgbC[i] * c.z) / invZ,
          )
      }
      color[start + 3] = 255
    }
  }
}
function angles(value) {
  check(!Array.isArray(value) || value.length === 2, 'Model angles require two endpoints')
  const [a, b] = Array.isArray(value) ? value : [value, value]
  check(Number.isFinite(a) && Number.isFinite(b), 'Model angles must be degrees or [from,to] pairs')
  return [a, b]
}
function raster(mesh, { yaw, pitch, size, frames, index }) {
  const t = index / Math.max(1, frames - 1)
  const angle = ([a, b]) => ((a + (b - a) * t) * Math.PI) / 180
  const rotatePoint = rotate(angle(yaw), angle(pitch))
  const points = mesh.points.map((p) => {
    const [x, y, z] = rotatePoint(p),
      invZ = 1 / (5 - z)
    return { x: size * (0.5 + 2.32 * x * invZ) - 0.5, y: size * (0.5 - 2.32 * y * invZ) - 0.5, z: invZ }
  })
  const target = {
    depth: new Float32Array(size * size),
    color: Buffer.alloc(size * size * 4),
    size,
    points,
    normals: mesh.normals.map(rotatePoint),
  }
  for (const face of mesh.faces) triangle(face, target)
  return target.color
}

// Each worker owns a complete frame. Transfer its pixels directly, then schedule its
// next job only as the encoder consumes the previous one. No unbounded reorder queue.
if (parentPort && workerData?.job === 'studio:turntable') {
  const { mesh, settings } = workerData
  parentPort.on('message', (index) => {
    const pixels = raster(mesh, { ...settings, index })
    parentPort.postMessage(pixels, [pixels.buffer])
  })
}
async function* pixels(mesh, settings) {
  const { size, from, to } = settings
  // Small jobs take less time than starting workers. Avoid cloning large geometry.
  const count = Math.min(4, availableParallelism() - 2)
  if (
    to - from < 8 ||
    size * size * (to - from) < 16e6 ||
    count < 2 ||
    mesh.faces.length + mesh.points.length + mesh.normals.length > 100000
  ) {
    for (let i = from; i < to; i++) yield raster(mesh, { ...settings, index: i })
    return
  }
  const pool = []
  try {
    for (let i = 0; i < count; i++) {
      const worker = new Worker(new URL(import.meta.url), {
        workerData: { job: 'studio:turntable', mesh, settings },
      })
      const messages = on(worker, 'message')
      pool.push({ worker, messages })
      worker.postMessage(from + i)
    }
    for (let i = from; i < to; i++) {
      const { worker, messages } = pool[(i - from) % count]
      const {
        value: [data],
      } = await messages.next()
      if (i + count < to) worker.postMessage(i + count)
      yield data
    }
  } finally {
    await Promise.all(pool.map(({ worker }) => worker.terminate()))
  }
}

// The native video sampler rounds scene-local time to the nearest frame in f32.
// Edits and media seeks still go through FFmpeg so their trim and loop semantics stay intact.
function samples(entry, { stage, frame, metadata, frames, range }) {
  const all = { from: 0, to: frames }
  if (entry.edit !== undefined || entry.start_sec || frames === 1) return all
  // Keep a video for inspection so the model still counts as dynamic media.
  if (metadata) return { from: 0, to: 1 }
  if (!Number.isFinite(entry.from ?? 0) || entry.from < 0) return all
  const start = Math.fround(entry.from ?? 0)
  function index(n) {
    const time = Math.fround(n / stage.fps)
    const local = Math.max(0, Math.fround(time - start))
    return Math.min(frames - 1, Math.round(Math.fround(local * stage.fps)))
  }
  if (frame != null) {
    const from = index(frame)
    return { from, to: from + 1, still: true }
  }
  if (range) return { from: index(range.from), to: index(range.to - 1) + 1 }
  return all
}

async function bake(entry, { stage, cache, frame, metadata, range }) {
  const model = entry.model ?? {}
  check(
    typeof model === 'object' &&
      !Array.isArray(model) &&
      Object.keys(model).every((k) =>
        ['resolution', 'yaw', 'pitch', 'material', 'materials'].includes(k),
      ),
    'Expected OBJ model settings',
  )
  check(entry.src.toLowerCase().endsWith('.obj'), 'Models require a .obj file')
  const size = model.resolution ?? 768
  check(Number.isInteger(size) && size >= 64 && size <= 2048, 'Model resolution must be 64..2048')
  check(statSync(entry.src).size <= 24 * 1024 * 1024, 'OBJ exceeds 24 MiB')
  const data = readFileSync(entry.src, 'utf8')
  const frames = Array.isArray(model.yaw ?? []) || Array.isArray(model.pitch) ? frameCount(stage) : 1
  const { from, to, still } = samples(entry, { stage, frame, metadata, frames, range })
  const identity = ['mesh2', model, frames, stage.fps, hash(data)]
  if (from !== 0 || to !== frames) identity.push(from, to)
  const key = hash(JSON.stringify(identity))
  const ext = still ? '.png' : '.mkv'
  const file = join(cache, key + ext)
  await cachedFile(file, async (target) => {
    const mesh = parse(data, model)
    check(
      size * size * frames <= 4e9 && mesh.faces.length * frames < 8e7,
      'Reduce model resolution, complexity or duration',
    )
    const yaw = angles(model.yaw ?? [-24, 26]),
      pitch = angles(model.pitch ?? 18)
    // The native sampler applies an fps filter. Hold the first selected picture back to
    // time zero, then retain absolute PTS so seeking to frame N still yields frame N.
    const timing =
      from && !still ? ['-vf', `setpts='if(eq(N,0),0,N+${from})'`, '-fps_mode', 'passthrough'] : []
    const ff = spawn(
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
        size + 'x' + size,
        '-framerate',
        String(stage.fps),
        '-i',
        'pipe:0',
        ...timing,
        ...(still
          ? ['-c:v', 'png', '-compression_level', '1', '-frames:v', '1']
          : ['-c:v', 'ffv1', '-pix_fmt', 'bgra']),
        target,
      ],
      { stdio: ['pipe', 'ignore', 'pipe'] },
    )
    let error = ''
    const closed = new Promise((resolve) => {
      ff.on('error', (e) => {
        error = e.message
        resolve(1)
      })
      ff.on('close', (code) => resolve(code))
    })
    ff.stderr.on('data', (data) => {
      error += data
    })
    try {
      await pipeline(pixels(mesh, { yaw, pitch, size, frames, from, to }), ff.stdin)
      check((await closed) === 0, 'Model encoder failed: ' + error)
    } finally {
      if (ff.exitCode === null) ff.kill()
    }
  })
  return file
}
export async function models(stage, options) {
  const textures = stage.surfaces.flatMap((s) => s.textures ?? [])
  for (const texture of textures) {
    if (!texture.model && !texture.src.toLowerCase().endsWith('.obj')) continue
    texture.src = await bake(texture, { stage, ...options })
    delete texture.model
  }
}
