// One traversal for hashing, relocation and freezing. Never crawl an entire project directory.
import { createHash, randomUUID } from 'node:crypto'
import {
  createReadStream,
  existsSync,
  readFileSync,
  writeFileSync,
  mkdirSync,
  mkdtempSync,
  renameSync,
  rmSync,
  statSync,
  copyFileSync,
  readdirSync,
  realpathSync,
} from 'node:fs'
import { dirname, basename, extname, join, relative, resolve, isAbsolute } from 'node:path'
import { pathToFileURL } from 'node:url'

export const hash = (data) => createHash('sha256').update(data).digest('hex')
export function fail(message, { code = 'invalid_film', ...fields } = {}) {
  throw Object.assign(new Error(message), { code, ...fields })
}
export function check(value, message) {
  if (!value) fail(message)
}
export function read(file) {
  check(statSync(file).size <= 128 * 1024 * 1024, 'Film JSON exceeds 128 MiB')
  return JSON.parse(readFileSync(file, 'utf8'))
}
export async function digest(file) {
  const h = createHash('sha256')
  for await (const chunk of createReadStream(file, { highWaterMark: 1024 * 1024 })) h.update(chunk)
  return h.digest('hex')
}
export function atomic(file, data) {
  mkdirSync(dirname(file), { recursive: true })
  const tmp = file + '.' + randomUUID() + '.tmp'
  try {
    writeFileSync(tmp, data, { flag: 'wx' })
    renameSync(tmp, file)
  } finally {
    rmSync(tmp, { force: true })
  }
}
export async function intact(path) {
  const receipt = path + '.sha256'
  return (
    existsSync(path) && existsSync(receipt) && readFileSync(receipt, 'utf8') === (await digest(path))
  )
}

// Keep in-progress files private, even when two CLI jobs compute the same key.
export async function cachedFile(path, build) {
  if (await intact(path)) return { path, cached: true }
  const scratch = mkdtempSync(join(dirname(path), 'encode-'))
  try {
    const partial = join(scratch, basename(path))
    await build(partial)
    const checksum = await digest(partial)
    renameSync(partial, path)
    atomic(path + '.sha256', checksum)
    return { path, cached: false }
  } finally {
    rmSync(scratch, { recursive: true, force: true })
  }
}

export function inside(root, path) {
  const rel = relative(root, realpathSync(path))
  if (isAbsolute(rel) || rel === '..' || rel.startsWith('../') || rel.startsWith('..\\'))
    fail('Input escapes project root', { code: 'outside_root' })
}
function inline(uri, cache) {
  const parts = /^data:(image\/svg\+xml|model\/obj|text\/wgsl)(;base64)?,(.*)$/s.exec(uri)
  check(parts && uri.length <= 8 * 1024 * 1024, 'Inline assets must be SVGs, OBJs, or WGSL up to 8 MiB')
  const bytes = parts[2] ? Buffer.from(parts[3], 'base64') : Buffer.from(decodeURIComponent(parts[3]))
  const ext = parts[1] === 'model/obj' ? '.obj' : parts[1] === 'text/wgsl' ? '.wgsl' : '.svg'
  const path = join(cache, hash(bytes) + ext)
  if (!existsSync(path) || !readFileSync(path).equals(bytes)) atomic(path, bytes)
  return path
}
export function refs(film, convert) {
  const visit = (object, key = 'src') => {
    const value = object[key]
    check(
      typeof value === 'string' && value.trim() && !/[\0\n\r]/.test(value),
      'Asset paths must be nonempty strings',
    )
    object[key] = convert(value)
  }
  function audio(clip) {
    check(clip && typeof clip.src === 'string', 'Expected audio clip with a source')
    if (!clip.src.startsWith('sfx:')) visit(clip)
  }
  for (const { stage } of film.scenes) {
    const layers = [
      ...stage.surfaces.flatMap((o) => o.textures ?? []),
      ...(stage.overlay ?? []).filter((o) => ['layer', 'image'].includes(o.type)),
    ]
    for (const layer of layers) {
      visit(layer)
      if (layer.detail) visit(layer.detail)
      if (layer.edit?.mask) visit(layer.edit, 'mask')
      if (layer.edit?.blend) visit(layer.edit.blend)
      if (layer.producer?.files) {
        check(Array.isArray(layer.producer.files), 'producer.files must be an array')
        for (const i of layer.producer.files.keys()) visit(layer.producer.files, i)
      }
    }
    if (stage.shader) visit(stage.shader)
    for (const i of (stage.fonts ?? []).keys()) visit(stage.fonts, i)
    for (const clip of stage.audio ?? []) audio(clip)
  }
  for (const clip of film.audio ?? []) audio(clip)
  return film
}

export function members(path) {
  const pattern = /^(.*?)%\d*d(.*)$/.exec(basename(path))
  if (!pattern && !statSync(path).isDirectory()) return [path]
  const dir = pattern ? dirname(path) : path
  const files = readdirSync(dir, { withFileTypes: true })
    .filter((entry) => {
      if (!entry.isFile() && !entry.isSymbolicLink()) return false
      const name = entry.name
      if (!pattern) return /\.(png|jpe?g)$/i.test(name)
      return (
        name.startsWith(pattern[1]) &&
        name.endsWith(pattern[2]) &&
        /^\d+$/.test(name.slice(pattern[1].length, name.length - pattern[2].length))
      )
    })
    .map((e) => join(dir, e.name))
    .sort()
  check(files.length > 0, 'No sequence frames in ' + path)
  return files
}

export async function identity(path) {
  const files = members(path)
  if (files.length === 1 && files[0] === path) return (await digest(path)) + extname(path)
  const h = createHash('sha256')
  for (const file of files) h.update(JSON.stringify([basename(file), await digest(file)]))
  return h.digest('hex')
}

// Limit concurrent native processes, preserve timeline order, and drain running
// children on failure before the caller removes their shared scratch directory.
export async function parallel(items, work = (job) => job()) {
  const results = []
  let next = 0
  async function worker() {
    while (next < items.length) {
      const index = next++
      try {
        results[index] = await work(items[index], index)
      } catch (error) {
        next = items.length
        throw error
      }
    }
  }
  const workers = await Promise.allSettled([worker(), worker()])
  for (const result of workers) if (result.status === 'rejected') throw result.reason
  return results
}

export async function normalized(stage, ids = new Map()) {
  const paths = new Set()
  const film = { scenes: [{ stage: structuredClone(stage) }] }
  refs(film, (path) => {
    paths.add(path)
    return path
  })
  const values = new Map()
  for (const path of paths) {
    if (!ids.has(path)) ids.set(path, identity(path))
    values.set(path, await ids.get(path))
  }
  return refs(film, (path) => values.get(path)).scenes[0].stage
}
export async function fingerprint(stage, ids) {
  return hash(JSON.stringify(await normalized(stage, ids)))
}
export const frameCount = (stage) => Math.round(Math.fround(Math.fround(stage.duration_sec) * stage.fps))
function format(film) {
  check(film && typeof film === 'object', 'Expected a film')
  if (!Object.hasOwn(film, 'scenes') && !Object.hasOwn(film, 'shots') && film.surfaces) {
    const { width = 1920, height = 1080, fps = 24 } = film
    return format({ version: 1, width, height, fps, scenes: [{ name: 'main', stage: film }] })
  }
  check(film.version === 1 && !film.shots && !film.surfaces, 'Expected an unambiguous version 1 film')
  check(
    Object.keys(film).every((k) =>
      ['$schema', 'version', 'width', 'height', 'fps', 'audio', 'mix', 'scenes'].includes(k),
    ),
    'Unexpected field in film',
  )
  check(film.audio === undefined || Array.isArray(film.audio), 'Film audio must be an array')
  check(
    Array.isArray(film.scenes) && film.scenes.length > 0 && film.scenes.length <= 512,
    'Expected 1 to 512 scenes',
  )
  const { width, height, fps } = film
  check(
    [width, height].every((x) => Number.isInteger(x) && x >= 64 && x <= 8192) && width * height <= 36e6,
    'Film dimensions must be 64–8192 pixels and at most 36 megapixels',
  )
  check(Number.isInteger(fps) && fps > 0 && fps <= 240, 'Invalid film fps')
  const names = new Set()
  for (const [index, entry] of film.scenes.entries()) {
    const { name, stage } = entry ?? {}
    check(
      typeof name === 'string' &&
        name.trim() &&
        !/[\r\n\0]/.test(name) &&
        name.length <= 120 &&
        !names.has(name),
      'Invalid or duplicate name at scenes[' + index + ']',
    )
    names.add(name)
    check(
      Object.keys(entry).every((k) => ['name', 'stage', 'marks', 'capture'].includes(k)),
      'Unexpected scene field in ' + name,
    )
    check(
      stage && typeof stage === 'object' && !('scenes' in stage) && !('shots' in stage),
      'Expected a stage for ' + name,
    )
    for (const key of ['overlay', 'fonts', 'audio', 'cuts'])
      check(stage[key] === undefined || Array.isArray(stage[key]), key + ' must be an array in ' + name)
    check(
      stage && Array.isArray(stage.surfaces) && stage.surfaces.length <= 4096 && stage.camera,
      'Missing camera or invalid surfaces in ' + name,
    )
    check(
      ['width', 'height', 'fps'].every((key) => stage[key] === undefined || stage[key] === film[key]),
      'Scene format differs from film in ' + name,
    )
    Object.assign(stage, { width, height, fps })
    check(
      Number.isFinite(stage.duration_sec) && frameCount(stage) >= 1 && frameCount(stage) <= 1000000,
      'Invalid duration in ' + name,
    )
  }
  return film
}
let importSeq = 0

export async function load(path, options) {
  const file = resolve(path),
    base = dirname(file)
  const cache = resolve(options.cache ?? process.env.STUDIO_CACHE ?? join(base, '.studio'))
  if (options.root) inside(options.root, file)
  let data,
    varied = false
  if (/\.(ts|js|mjs)$/.test(file)) {
    if (options.root && !options.allow_scripts)
      fail('MCP accepts frozen JSON by default. To run trusted code start it with --allow-scripts.', {
        code: 'untrusted_script',
      })
    const url = pathToFileURL(file)
    if (process.env.STUDIO_WARM_WORKER === '1') url.searchParams.set('version', String(++importSeq))
    else if (options.root) url.searchParams.set('version', await digest(file))
    const source = await import(url.href)
    if (options.variant && typeof source.default !== 'function')
      fail('--variant needs a default-exported function receiving {variant}')
    let film =
      typeof source.default === 'function'
        ? await source.default({
            variant: options.variant ?? undefined,
            aspect: options.aspect ?? undefined,
          })
        : source.default
    check(film, 'A trusted script must default export a film')
    for (const edit of options.retime ?? []) {
      const match = /^(.+)\.([^.]+)=([0-9]+(?:\.[0-9]+)?)$/.exec(edit)
      check(
        match && typeof film.retime === 'function',
        'Expected --retime scene.mark=seconds with a director film',
      )
      film = film.retime(match[1], { [match[2]]: Number(match[3]) })
    }
    if (options.aspect) {
      check(typeof film.reframe === 'function', 'Aspect changes require a director film with reframe()')
      const [width, height] = { portrait: [1080, 1920], landscape: [1920, 1080], square: [1080, 1080] }[
        options.aspect
      ]
      film = film.reframe({ width, height })
    }
    if (options.treatment && typeof film.vary === 'function') {
      film = film.vary(options.treatment)
      varied = true
    }
    data = JSON.parse(JSON.stringify(film))
  } else {
    check(
      !options.aspect && !options.variant && !options.retime?.length,
      'Recompose or select a variant from the authored script before freezing it',
    )
    data = read(file)
  }
  const sources = new Set([file])
  const film = refs(format(data), (src) => {
    if (src.startsWith('data:')) {
      const path = inline(src, cache)
      sources.add(path)
      return path
    }
    const path = resolve(base, src)
    if (options.root) {
      inside(options.root, /%\d*d/.test(basename(path)) ? dirname(path) : path)
      const files = members(path)
      for (const entry of files) {
        inside(options.root, entry)
        check(statSync(entry).isFile(), 'Asset must be a regular file')
      }
    }
    sources.add(path)
    return path
  })
  let offset = 0
  const scenes = film.scenes.map(({ name, stage, marks = {} }) => {
    const start = offset
    offset += frameCount(stage)
    check(
      marks &&
        typeof marks === 'object' &&
        !Array.isArray(marks) &&
        Object.entries(marks).every(
          ([key, v]) => key.trim() && Number.isInteger(v) && v >= 0 && v < offset - start,
        ),
      'Invalid marks in ' + name,
    )
    return { name, stage, marks, start, end: offset }
  })
  return {
    film,
    varied,
    base,
    file,
    cache,
    scenes,
    sources,
    frames: offset,
    root: options.root ?? null,
    allow_scripts: Boolean(options.allow_scripts),
  }
}

export function select(project, name) {
  if (name == null) return project.scenes
  const scene = project.scenes.find((s) => s.name === name)
  if (!scene)
    fail('Unknown scene ' + name, { code: 'unknown_scene', choices: project.scenes.map((s) => s.name) })
  return [scene]
}
export function destination(file, { project, ext }) {
  const output = resolve(file)
  check(extname(output).toLowerCase() === ext, 'Expected a ' + ext + ' output')
  for (const path of project.sources) {
    if (
      path === output ||
      (existsSync(output) && existsSync(path) && realpathSync(output) === realpathSync(path)) ||
      (existsSync(path) && statSync(path).isDirectory() && dirname(output) === path) ||
      (/%\d*d/.test(path) && dirname(path) === dirname(output))
    )
      fail('Refusing to overwrite an input: ' + output, { code: 'input_collision' })
  }
  mkdirSync(dirname(output), { recursive: true })
  return output
}
export async function freeze(project, out) {
  const output = resolve(out)
  if (existsSync(output)) fail('Pack destination already exists: ' + output, { code: 'output_exists' })
  mkdirSync(dirname(output), { recursive: true })
  const tmp = mkdtempSync(join(dirname(output), '.pack-'))
  const assets = new Map(),
    files = {}
  try {
    const film = structuredClone(project.film)
    delete film.$schema
    for (const scene of film.scenes) delete scene.stage.$schema
    refs(film, (path) => {
      assets.set(path, null)
      return path
    })
    for (const path of assets.keys()) {
      const items = members(path),
        id = await identity(path)
      const single = items.length === 1 && items[0] === path
      const rel = 'assets/' + id
      for (const item of items) {
        const name = single ? rel : rel + '/' + basename(item)
        const target = join(tmp, name)
        mkdirSync(dirname(target), { recursive: true })
        copyFileSync(item, target)
        files[name] = await digest(target)
      }
      assets.set(path, rel)
    }
    refs(film, (path) => assets.get(path))
    writeFileSync(join(tmp, 'film.json'), JSON.stringify(film))
    files['film.json'] = await digest(join(tmp, 'film.json'))
    writeFileSync(
      join(tmp, 'manifest.json'),
      JSON.stringify({ version: 1, algorithm: 'sha256', files }, null, 2),
    )
    renameSync(tmp, output)
    return {
      output: join(output, 'film.json'),
      files: Object.keys(files).length,
      sha256: files['film.json'],
    }
  } finally {
    rmSync(tmp, { force: true, recursive: true })
  }
}

// A manifest can establish integrity only relative to the copy supplied by its author.
// Restrict paths before opening or hashing them, including symlinks in intermediate directories.
export async function verify(folder) {
  const root = realpathSync(folder)
  const manifest = join(root, 'manifest.json')
  inside(root, manifest)
  const { version, algorithm, files } = read(manifest)
  check(
    version === 1 &&
      algorithm === 'sha256' &&
      files &&
      typeof files === 'object' &&
      Object.hasOwn(files, 'film.json'),
    'Invalid pack manifest',
  )
  for (const [name, sha] of Object.entries(files)) {
    check(
      (name === 'film.json' || /^assets\/[^/]+(?:\/[^/]+)?$/.test(name)) &&
        !name.split('/').some((s) => s === '.' || s === '..') &&
        !/[\\\r\n\0]/.test(name) &&
        /^[a-f0-9]{64}$/.test(sha),
      'Invalid manifest entry',
    )
    const file = join(root, name)
    if (!existsSync(file)) fail('Missing pack member: ' + name, { code: 'missing_asset', path: name })
    inside(root, file)
    if (!statSync(file).isFile() || sha !== (await digest(file)))
      fail('Checksum mismatch: ' + name, { code: 'checksum_mismatch', path: name })
  }
  const input = join(root, 'film.json')
  const film = format(read(input))
  refs(film, (name) => {
    check(
      name.startsWith('assets/') && !name.split('/').some((s) => s === '..' || s === '.'),
      'Unexpected pack reference',
    )
    const path = join(root, name)
    inside(root, path)
    for (const entry of members(path)) {
      inside(root, entry)
      const rel = relative(root, entry).split('\\').join('/')
      check(Object.hasOwn(files, rel), 'Missing manifest entry for ' + rel)
    }
    return name
  })
  return { passed: true, files: Object.keys(files).length, sha256: files['film.json'], film: input }
}
