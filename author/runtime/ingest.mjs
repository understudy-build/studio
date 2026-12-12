// Convert a local capture or generator delivery to editable shots. No providers or credentials.
import { execFileSync } from 'node:child_process'
import {
  copyFileSync,
  existsSync,
  mkdirSync,
  mkdtempSync,
  realpathSync,
  renameSync,
  rmSync,
  statSync,
  writeFileSync,
} from 'node:fs'
import { basename, dirname, extname, isAbsolute, join, resolve } from 'node:path'
import { fail, inside, members, read } from './files.mjs'

function check(test, message) {
  if (!test) fail(message, { code: 'invalid_capture' })
}

function record(value, label) {
  check(value && typeof value === 'object' && !Array.isArray(value), 'Expected an object for ' + label)
  return value
}

const positive = (value) => Number.isFinite(value) && value > 0
const validName = (value) =>
  typeof value === 'string' && value.trim().length && value.length <= 120 && !/[\r\n\0]/.test(value)
const pattern = (path) => /%\d*d/.test(basename(path))

function probe(file) {
  let data
  try {
    data = JSON.parse(
      execFileSync(
        'ffprobe',
        [
          '-v',
          'error',
          '-protocol_whitelist',
          'file',
          '-format_whitelist',
          'mov,matroska,webm,avi,gif,png_pipe,jpeg_pipe,image2',
          '-show_entries',
          'stream=codec_type,codec_name,width,height,avg_frame_rate,duration:stream_side_data=rotation:format=duration',
          '-of',
          'json',
          '-i',
          file,
        ],
        { encoding: 'utf8', stdio: 'pipe', timeout: 30000 },
      ),
    )
  } catch (error) {
    fail('Could not probe ' + basename(file) + '. ' + (error.stderr?.trim() || error.message), {
      code: 'probe_failed',
    })
  }
  const video = data.streams.find((stream) => stream.codec_type === 'video')
  check(video?.width > 0 && video.height > 0, 'No picture in ' + basename(file))
  check(
    !video.side_data_list?.some((item) => item.rotation),
    'Bake display rotation into the source before ingest',
  )
  const [a, b] = video.avg_frame_rate.split('/').map(Number)
  return {
    width: video.width,
    height: video.height,
    fps: a / b,
    codec: video.codec_name,
    duration: Number(video.duration ?? data.format?.duration),
    audio: data.streams.some((stream) => stream.codec_type === 'audio'),
  }
}

function open(path, root) {
  if (root) inside(root, pattern(path) ? dirname(path) : path)
  const multiple = pattern(path) || statSync(path).isDirectory()
  const files = multiple ? members(path) : [path]
  for (const file of files) {
    if (root) inside(root, file)
    check(statSync(file).isFile(), 'Expected a local media file')
  }
  const ext = extname(files[0]).toLowerCase()
  const image = ['.png', '.jpg', '.jpeg'].includes(ext)
  check(
    image || (!multiple && ['.mp4', '.mov', '.webm', '.mkv', '.m4v', '.avi', '.gif'].includes(ext)),
    'Unsupported media type ' + ext,
  )
  const info = probe(files[0])
  if (image)
    check(['png', 'mjpeg'].includes(info.codec), 'The file contents do not match an image extension')
  const kind = multiple ? 'sequence' : image ? 'still' : 'video'
  return { ...info, kind, files, ext }
}

function copy(source, { folder, index }) {
  const id = 'assets/' + String(index + 1).padStart(3, '0')
  if (source.kind === 'sequence') {
    mkdirSync(join(folder, id))
    for (const file of source.files) copyFileSync(file, join(folder, id, basename(file)))
    return id
  }
  const src = id + source.ext
  copyFileSync(source.files[0], join(folder, src))
  return src
}

// DOMRects are viewport CSS pixels. Store the converted boxes in source pixels
// so later edits can reframe the original, including high-DPI captures.
function framing(clip, { source, aspect }) {
  const { width, height } = source
  const viewport = record(clip.viewport ?? { width, height }, 'viewport')
  check(positive(viewport.width) && positive(viewport.height), 'Invalid viewport dimensions')
  const regions = Object.create(null)
  const sx = width / viewport.width
  const sy = height / viewport.height
  for (const [name, box] of Object.entries(record(clip.regions ?? {}, 'regions'))) {
    const { x, y, width: w, height: h } = record(box, name)
    check(
      validName(name) &&
        positive(w) &&
        positive(h) &&
        [x, y].every(Number.isFinite) &&
        x >= 0 &&
        y >= 0 &&
        x + w <= viewport.width &&
        y + h <= viewport.height,
      'Region outside the capture or empty: ' + name,
    )
    regions[name] = { x: x * sx, y: y * sy, width: w * sx, height: h * sy }
  }
  const { focus } = clip
  check(
    focus === undefined || (validName(focus) && Object.hasOwn(regions, focus)),
    'Unknown focus region ' + String(focus),
  )
  const box = focus === undefined ? { x: 0, y: 0, width, height } : regions[focus]
  // One world unit per source height. At 36 mm the vertical field spans
  // distance * 20.25 / 36 units. Keep the whole box in frame without distortion.
  const viewHeight = Math.max(box.height, box.width / aspect)
  const center = (value, { size, span }) =>
    span >= size ? size / 2 : Math.max(span / 2, Math.min(value, size - span / 2))
  const cx = center(box.x + box.width / 2, { size: width, span: viewHeight * aspect })
  const cy = center(box.y + box.height / 2, { size: height, span: viewHeight })
  // For tiny controls, enlarge the whole layout to keep the near plane in front of the camera.
  const unit = Math.min(height, viewHeight * 16)
  const span = viewHeight / unit
  const target = [(cx - width / 2) / unit, (height / 2 - cy) / unit, 0]
  const camera = {
    target,
    distance: (span * 36) / 20.25,
    elevation_deg: 0,
    azimuth_deg: 0,
    focal_mm: 36,
  }
  const capture = Object.keys(regions).length ? { width, height, regions, focus } : undefined
  return { camera, capture, size: [width / unit, height / unit] }
}

function shot(clip, { source, film, name }) {
  const { fps, width, height } = film
  const { kind, src } = source
  const start = clip.start_sec ?? 0
  check(
    Number.isFinite(start) && start >= 0 && (!start || kind !== 'still'),
    'Invalid source start for ' + name,
  )
  check(clip.muted === undefined || typeof clip.muted === 'boolean', 'Expected a boolean for muted')
  const length = kind === 'sequence' ? source.files.length / fps : source.duration
  const duration = clip.duration_sec ?? (kind === 'still' ? 3 : length - start)
  const frames = Math.max(1, Math.round(duration * fps))
  check(
    positive(duration) && frames <= 1e6 && (kind === 'still' || !positive(length) || start < length),
    'Invalid duration or empty trim for ' + name,
  )
  const { camera, capture, size } = framing(clip, { source, aspect: width / height })
  const texture = start ? { src, start_sec: start } : { src }
  const surface = { name, position: [0, 0, 0], size, textures: [texture] }
  const stage = { duration_sec: frames / fps, camera, surfaces: [surface] }
  if (kind === 'video' && source.audio && !clip.muted)
    stage.audio = [{ src, at: 0, start_sec: start, duration_sec: frames / fps }]
  film.scenes.push({ name, capture, stage })
  return { name, frames, kind, src, focus: clip.focus, audio: !!stage.audio }
}

function format(manifest, source) {
  const defaultFps = source.kind === 'video' && positive(source.fps) ? Math.round(source.fps) : 24
  const fps = manifest.fps ?? Math.max(1, Math.min(defaultFps, 240))
  const width = manifest.width ?? Math.max(64, Math.ceil(source.width / 8) * 8)
  const height = manifest.height ?? Math.max(64, Math.ceil(source.height / 2) * 2)
  check(Number.isInteger(fps) && fps > 0 && fps <= 240, 'Expected integer fps from 1 to 240')
  check(
    [width, height].every((n) => Number.isInteger(n) && n >= 64 && n <= 8192 && n % 2 === 0) &&
      width % 8 === 0 &&
      width * height <= 36e6,
    'Use a width divisible by 8 and an even height, both 64–8192 and up to 36 megapixels',
  )
  return { version: 1, width, height, fps, scenes: [] }
}

function convert(manifest, { root, folder }) {
  const { clips } = manifest
  check(
    manifest.version === 1 && Array.isArray(clips) && clips.length > 0 && clips.length <= 512,
    'Expected a version 1 capture with 1 to 512 clips',
  )
  mkdirSync(join(folder, 'assets'))
  const sources = new Map()
  const scenes = []
  const names = new Set()
  let film
  for (const item of clips) {
    const clip = record(item, 'clip')
    check(
      typeof clip.src === 'string' &&
        clip.src.trim() &&
        !/[\r\n\0]/.test(clip.src) &&
        (!root || !isAbsolute(clip.src)),
      'Expected a local relative clip path',
    )
    const path = resolve(root ?? '.', clip.src)
    const name = clip.name ?? basename(path, extname(path))
    check(
      validName(name) && !names.has(name),
      'Invalid or duplicate clip name. Give each scene a unique name.',
    )
    names.add(name)
    let source = sources.get(path)
    if (!source) {
      source = open(path, root)
      film ??= format(manifest, source)
      source.src = copy(source, { folder, index: sources.size })
      sources.set(path, source)
    }
    scenes.push(shot(clip, { source, film, name }))
  }
  writeFileSync(join(folder, 'film.json'), JSON.stringify(film, null, 2) + '\n')
  const { width, height, fps } = film
  return { width, height, fps, scenes, assets: [...sources.values()].map((s) => s.src) }
}

export async function ingest(req) {
  const path = resolve(req.path)
  const out = resolve(req.out)
  if (existsSync(out)) fail('Choose a new film directory', { code: 'output_exists' })
  const json = extname(path).toLowerCase() === '.json'
  const root = json ? realpathSync(dirname(path)) : undefined
  const manifest = json ? record(read(path), 'capture') : { version: 1, clips: [{ src: path }] }
  mkdirSync(dirname(out), { recursive: true })
  const folder = mkdtempSync(join(dirname(out), '.ingest-'))
  try {
    const report = convert(manifest, { root, folder })
    renameSync(folder, out)
    const film = join(out, 'film.json')
    return { version: 1, film, output: film, ...report }
  } finally {
    rmSync(folder, { recursive: true, force: true })
  }
}
