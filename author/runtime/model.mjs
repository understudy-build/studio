// A small OBJ turntable renderer. Resolve one mesh and its lighting before the stage camera
// samples the resulting RGBA stream. No MTL, scripts or external file references are opened.
import { spawn } from 'node:child_process'
import { pipeline } from 'node:stream/promises'
import { existsSync, mkdtempSync, readFileSync, rmSync, renameSync, statSync } from 'node:fs'
import { join } from 'node:path'
import { check, hash, frameCount, digest, atomic } from './files.mjs'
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
function triangle(vertices, { color, depth, size }) {
  const [a, b, c] = vertices
  const det = (b.y - c.y) * (a.x - c.x) + (c.x - b.x) * (a.y - c.y)
  if (Math.abs(det) < 1e-8) return
  const minX = Math.max(0, Math.ceil(Math.min(a.x, b.x, c.x))),
    maxX = Math.min(size - 1, Math.floor(Math.max(a.x, b.x, c.x)))
  const minY = Math.max(0, Math.ceil(Math.min(a.y, b.y, c.y))),
    maxY = Math.min(size - 1, Math.floor(Math.max(a.y, b.y, c.y)))
  for (let y = minY; y <= maxY; y++)
    for (let x = minX; x <= maxX; x++) {
      const u = ((b.y - c.y) * (x - c.x) + (c.x - b.x) * (y - c.y)) / det
      const v = ((c.y - a.y) * (x - c.x) + (a.x - c.x) * (y - c.y)) / det
      const w = 1 - u - v
      if (Math.min(u, v, w) < -1e-7) continue
      const invZ = u * a.z + v * b.z + w * c.z,
        index = y * size + x
      if (invZ <= depth[index]) continue
      depth[index] = invZ
      const start = index * 4
      for (let i = 0; i < 3; i++)
        color[start + i] = Math.round(
          (u * a.rgb[i] * a.z + v * b.rgb[i] * b.z + w * c.rgb[i] * c.z) / invZ,
        )
      color[start + 3] = 255
    }
}
function angle(value, f) {
  check(!Array.isArray(value) || value.length === 2, 'Model angles require two endpoints')
  const [a, b] = Array.isArray(value) ? value : [value, value]
  check(Number.isFinite(a) && Number.isFinite(b), 'Model angles must be degrees or [from,to] pairs')
  return ((a + (b - a) * f) * Math.PI) / 180
}
function raster(mesh, { model, size, t }) {
  const rotatePoint = rotate(angle(model.yaw ?? [-24, 26], t), angle(model.pitch ?? 18, t))
  const points = mesh.points.map((p) => {
    const [x, y, z] = rotatePoint(p),
      invZ = 1 / (5 - z)
    return { x: size * (0.5 + 2.32 * x * invZ) - 0.5, y: size * (0.5 - 2.32 * y * invZ) - 0.5, z: invZ }
  })
  const ns = mesh.normals.map(rotatePoint)
  const target = { depth: new Float32Array(size * size), color: Buffer.alloc(size * size * 4), size }
  for (const face of mesh.faces) {
    const tri = face.tri.map((p) => ({ ...points[p.v], rgb: light(ns[p.normal], face.paint) }))
    triangle(tri, target)
  }
  return target.color
}
async function bake(entry, { stage, cache }) {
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
  const key = hash(JSON.stringify(['mesh2', model, frames, stage.fps, hash(data)]))
  const file = join(cache, key + '.mkv')
  const stamp = file + '.sha256'
  if (existsSync(file) && existsSync(stamp) && readFileSync(stamp, 'utf8') === (await digest(file)))
    return file
  const mesh = parse(data, model)
  check(
    size * size * frames <= 4e9 && mesh.faces.length * frames < 8e7,
    'Reduce model resolution, complexity or duration',
  )
  const scratch = mkdtempSync(join(cache, 'obj-'))
  const target = join(scratch, 'turn.mkv')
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
      '-c:v',
      'ffv1',
      '-pix_fmt',
      'bgra',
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
  function* pixels() {
    for (let i = 0; i < frames; i++) yield raster(mesh, { model, size, t: i / Math.max(1, frames - 1) })
  }
  try {
    await pipeline(pixels(), ff.stdin)
    check((await closed) === 0, 'Model encoder failed: ' + error)
    atomic(stamp, await digest(target))
    renameSync(target, file)
    return file
  } finally {
    if (ff.exitCode === null) ff.kill()
    rmSync(scratch, { force: true, recursive: true })
  }
}
export async function models(stage, cache) {
  const textures = stage.surfaces.flatMap((s) => s.textures ?? [])
  for (const texture of textures) {
    if (!texture.model && !texture.src.toLowerCase().endsWith('.obj')) continue
    texture.src = await bake(texture, { stage, cache })
    delete texture.model
  }
}
