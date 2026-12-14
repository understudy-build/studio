import { randomUUID } from 'node:crypto'
import { createConnection } from 'node:net'
import { ingest } from './ingest.mjs'
import { models } from './model.mjs'
import { canDirectPipe, producers, renderDirectPipe } from './producer.mjs'
import { compare, variations } from './compare.mjs'
import { execFile } from 'node:child_process'
import { promisify } from 'node:util'
import { existsSync, mkdtempSync, renameSync, rmSync, mkdirSync, copyFileSync } from 'node:fs'
import { resolve, join, dirname } from 'node:path'
import { tmpdir } from 'node:os'
import {
  atomic,
  cachedFile,
  intact,
  check,
  destination,
  digest,
  fail,
  fingerprint,
  frameCount,
  freeze,
  hash,
  load,
  parallel,
  read,
  select,
  verify,
} from './files.mjs'
import * as media from './media.mjs'

const binary = process.env.STUDIO_BIN
let emitSink = (line) => process.stdout.write(line)
export function setEmitSink(fn) {
  emitSink = fn
}
const emit = (value) => emitSink(JSON.stringify({ version: 1, ...value }) + '\n')
const exec = promisify(execFile)

function daemonNative(args) {
  const sock = process.env.STUDIO_DAEMON_SOCK
  if (!sock) return null
  return new Promise((resolve, reject) => {
    const conn = createConnection(sock)
    let buf = ''
    conn.on('error', reject)
    conn.on('connect', () => {
      conn.write(
        JSON.stringify({
          cwd: process.cwd(),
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

async function run(bin, args) {
  try {
    if (bin === binary && process.env.STUDIO_DAEMON_SOCK) {
      const resp = await daemonNative(args)
      if (resp.code === 0) return resp.stdout
      throw Object.assign(new Error(resp.stderr || `studio exited ${resp.code}`), {
        stdout: resp.stdout,
        stderr: resp.stderr,
        code: resp.code,
      })
    }
    const { stdout } = await exec(bin, args.map(String), {
      encoding: 'utf8',
      maxBuffer: 24 * 1024 * 1024,
    })
    return stdout
  } catch (e) {
    const last = e.stderr?.trim().split('\n').at(-1)
    if (bin === binary && args[0] === 'qc' && e.stdout?.startsWith('{')) {
      const { report } = JSON.parse(e.stdout)
      if (report) fail(report.failures.join(', '), { code: 'qc_failed', report })
    }
    if (last?.startsWith('{')) {
      const detail = JSON.parse(last)
      fail(detail.message, detail)
    }
    fail(last || e.message, { code: e.code ?? 'tool_failure' })
  }
}
async function native(args) {
  const output = (await run(binary, [...args, '--json'])).trim()
  return JSON.parse(output.split('\n').at(-1))
}
function locate(scenes, req) {
  if (req.mark != null) {
    const matches = scenes.filter((s) => Object.hasOwn(s.marks, req.mark))
    check(matches.length === 1, 'Mark must identify one scene. Choose --scene for repeated names.')
    const scene = matches[0]
    return { scene, index: scene.marks[req.mark] }
  }
  const frame = req.frame + scenes[0].start
  const scene = scenes.find((s) => s.start <= frame && s.end > frame)
  if (!scene) fail('Frame outside the selected timeline', { code: 'frame_out_of_range' })
  return { scene, index: frame - scene.start }
}

async function materialize(scene, { ctx, frame, metadata = false, outRegions = null }) {
  const source = structuredClone(scene.stage)
  const regions = await producers(source, { ctx, scene, frame, metadata, range: scene.range })
  if (outRegions && regions) Object.assign(outRegions, regions)
  await models(source, { cache: ctx.cache, frame, metadata, range: scene.range })
  const stage = await media.prepare(source, ctx)
  stage.audio = await media.nativeAudio(stage.audio, ctx)
  const file = join(ctx.temp, randomUUID() + '.json')
  atomic(file, JSON.stringify(stage))
  return file
}
async function inspect(ctx) {
  const scenes = [],
    warnings = []
  const results = await parallel(ctx.scenes, async (entry) => {
    const file = await materialize(entry, { ctx, metadata: true })
    return native(['inspect', file])
  })
  for (const [i, result] of results.entries()) {
    const { name, start, end, marks } = ctx.scenes[i]
    warnings.push(...result.warnings.map((message) => ({ scene: name, message })))
    scenes.push({
      name,
      start,
      end,
      marks,
      surfaces: result.surfaces.length,
      media: result.media.length,
      audio: result.audio.length,
      cuts: result.cuts,
    })
  }
  const { width, height, fps } = ctx.film
  const score = await soundtrack(ctx)
  if (score)
    warnings.push(
      ...(await native(['inspect', score])).warnings.map((message) => ({ scope: 'film', message })),
    )
  return {
    kind: 'film',
    width,
    height,
    fps,
    frames: ctx.frames,
    duration_sec: ctx.frames / fps,
    scenes,
    warnings,
    assets: ctx.sources.size - 1,
    mix: ctx.film.mix,
    audio: ctx.film.audio?.length ?? 0,
  }
}
function motion(req) {
  return req.motion ? ['--motion', resolve(req.motion)] : []
}
function timeline(ctx, { frames = ctx.frames, cuts = [], audio = [] } = {}) {
  const { width, height, fps } = ctx.film
  return {
    width,
    height,
    fps,
    cuts,
    audio,
    duration_sec: frames / fps,
    camera: { target: [0, 0, 0], distance: 1, elevation_deg: 0 },
    surfaces: [],
  }
}
async function soundtrack(ctx) {
  if (!ctx.film.audio?.length) return null
  const file = join(ctx.temp, 'score.json')
  if (!existsSync(file)) {
    const audio = await media.nativeAudio(ctx.film.audio, ctx)
    atomic(file, JSON.stringify(timeline(ctx, { audio })))
  }
  return file
}
function cutsIn(scenes) {
  const offset = scenes[0].start
  return scenes
    .flatMap(({ start, stage }) => [
      start - offset,
      ...(stage.cuts ?? []).map((c) => c + start - offset),
    ])
    .slice(1)
}
function scaledLength(pixels, scale) {
  return Math.round(Math.fround(pixels * Math.fround(scale)))
}
async function quality(
  ctx,
  { path, frames = ctx.frames, cuts = cutsIn(ctx.scenes), audio, contact, scale = 1 },
) {
  const file = join(ctx.temp, 'qc.json')
  atomic(file, JSON.stringify(timeline(ctx, { frames, cuts })))
  const sheet = contact ? ['--contact-sheet', destination(contact, { project: ctx, ext: '.png' })] : []
  const [{ report }, sound] = await parallel([
    () => native(['qc', resolve(path), '--stage', file, ...sheet]),
    () => media.soundReport(resolve(path)),
  ])
  const width = scaledLength(ctx.film.width, scale)
  const height = scaledLength(ctx.film.height, scale)
  if (report.width !== width || report.height !== height)
    fail('Expected ' + width + 'x' + height + ' but received ' + report.width + 'x' + report.height, {
      code: 'wrong_dimensions',
    })
  if (audio && !sound.has_audio) fail('Expected an audio stream', { code: 'missing_audio' })
  if (audio && Math.abs(sound.duration_sec - frames / ctx.film.fps) > 0.1)
    fail('The audio and picture durations differ by more than 100 ms', { code: 'audio_duration' })
  return { ...report, sound, planned_cuts: cuts }
}
async function explain(ctx, req) {
  const { scene, index } = locate(select(ctx, req.scene), req)
  const outRegions = {}
  const file = await materialize(scene, { ctx, frame: index, metadata: true, outRegions })
  const info = await native(['explain', file, '--frame', index, ...motion(req)])
  const absolute_frame = scene.start + index
  const global_audio = []
  const score = await soundtrack(ctx)
  if (score) {
    const result = await native(['explain', score, '--frame', absolute_frame])
    global_audio.push(...result.audio)
    info.diagnostics.push(...result.diagnostics.map((d) => ({ ...d, scope: 'film' })))
  }
  const producer_regions = {}
  for (const [surfaceName, byFrame] of Object.entries(outRegions)) {
    if (byFrame[String(index)]) producer_regions[surfaceName] = byFrame[String(index)]
  }
  return {
    ...info,
    ...(Object.keys(producer_regions).length ? { producer_regions } : {}),
    scene: scene.name,
    absolute_frame,
    absolute_seconds: absolute_frame / ctx.film.fps,
    marks: scene.marks,
    global_audio,
    mix: ctx.film.mix,
  }
}
async function sheet(files, out) {
  if (files.length === 1) copyFileSync(files[0], out)
  else
    await run(binary, [
      'sheet',
      ...files,
      '--out',
      out,
      '--cols',
      files.length > 4 ? 2 : 1,
      '--tile-width',
      Math.min(1200, Math.floor(18000 / files.length)),
    ])
}
function cues(scene, req) {
  const frames = [...new Set([...Object.values(scene.marks), ...(req.cue ?? [])])]
  check(frames.length <= 4096, 'Select at most 4096 review cues per scene')
  return frames.length ? ['--cue', frames.join(',')] : []
}
async function review(ctx, req) {
  const scenes = select(ctx, req.scene),
    files = [],
    reports = [],
    diagnostics = []
  const limit = req.limit ?? 16
  const output = req.report_only
    ? null
    : destination(req.out ?? join(ctx.base, 'review', 'sheet.png'), { project: ctx, ext: '.png' })
  const score = await soundtrack(ctx)
  if (score) {
    const result = await native(['review', score, '--report-only', '--limit', 1])
    diagnostics.push(
      ...result.diagnostics.map((d) => ({ ...d, scope: 'film', absolute_frame: d.frame })),
    )
  }
  const visible = new Set(
    Array.from({ length: Math.min(limit, scenes.length) }, (_, i) =>
      Math.round((i * (scenes.length - 1)) / Math.max(1, Math.min(limit, scenes.length) - 1)),
    ),
  )
  // Reserve scarce evidence slots for failures, even in a long cut.
  let scans = []
  if (scenes.length > limit) {
    scans = await parallel(scenes, async (scene) => {
      const file = await materialize(scene, { ctx, metadata: true })
      return native(['review', file, '--report-only', '--limit', 1, ...cues(scene, req), ...motion(req)])
    })
    const problems = scans.flatMap((scan, i) => (scan.diagnostics.length ? [i] : []))
    const selected = [...new Set([...problems, ...visible])].slice(0, limit)
    visible.clear()
    selected.forEach((i) => visible.add(i))
  }
  let budget = limit
  const jobs = scenes.map((scene, i) => {
    const sampled = visible.has(i)
    const show = !!output && sampled
    const n = sampled ? Math.floor(budget / visible.size) : 1
    if (visible.delete(i)) budget -= n
    return { scene, sampled, show, n, out: join(ctx.temp, i + '.png') }
  })
  const results = await parallel(jobs, async ({ scene, show, n, out }, i) => {
    if (!show && scans[i]) return scans[i]
    const file = await materialize(scene, { ctx, metadata: !show })
    return native([
      'review',
      file,
      '--limit',
      n,
      '--label=' + (req.label ?? scene.name),
      ...cues(scene, req),
      ...motion(req),
      ...(show ? ['--out', out] : ['--report-only']),
    ])
  })
  for (const [i, report] of results.entries()) {
    const { scene, show, sampled, out } = jobs[i]
    if (show) files.push(out)
    diagnostics.push(
      ...report.diagnostics.map((d) => ({
        ...d,
        scene: scene.name,
        absolute_frame: scene.start + d.frame,
      })),
    )
    reports.push({
      name: scene.name,
      start: scene.start,
      end: scene.end,
      marks: scene.marks,
      samples: sampled ? report.samples : [],
      included: show,
    })
  }
  if (output) {
    const dir = mkdtempSync(join(dirname(output), '.review-'))
    try {
      const partial = join(dir, 'sheet.png')
      await sheet(files, partial)
      renameSync(partial, output)
    } finally {
      rmSync(dir, { force: true, recursive: true })
    }
  }
  return {
    output,
    passed: !diagnostics.length,
    diagnostics,
    scenes: reports,
    frames: reports.flatMap((r) => r.samples.map((s) => s.frame + r.start)),
  }
}

function scaleFor(stage) {
  if (Math.max(stage.width, stage.height) <= 960) return 1
  for (let n = 960; n >= 256; n -= 8) {
    const scale = n / Math.max(stage.width, stage.height)
    const w = scaledLength(stage.width, scale),
      h = scaledLength(stage.height, scale)
    if (w % 8 === 0 && h % 2 === 0 && Math.min(w, h) >= 64) return scale
  }
  return 1
}

let cachedRenderer = null
function renderer() {
  if (process.env.STUDIO_WARM_WORKER === '1' && cachedRenderer) return cachedRenderer
  // A still with only static assets also works on hosts without FFmpeg.
  const promise = Promise.all([
    digest(binary),
    run('ffmpeg', ['-version'])
      .then((version) => version.split('\n')[0])
      .catch((e) => {
        if (e.code !== 'ENOENT') throw e
        return null
      }),
  ])
  if (process.env.STUDIO_WARM_WORKER === '1') cachedRenderer = promise
  return promise
}

async function still(scene, { ctx, frame, scale = 1 }) {
  const source = await fingerprint(scene.stage, ctx.ids)
  const key = hash(JSON.stringify([ctx.tool, frame, scale, source]))
  const path = join(ctx.cache, key + '.png')
  return cachedFile(path, async (partial) => {
    if (scale === 1 && canDirectPipe(scene.stage)) {
      await renderDirectPipe(scene, { ctx, frame, target: partial })
      return
    }
    const file = await materialize(scene, { ctx, frame })
    await native(['stage', file, '--frame', frame, '--scale', scale, '--out', partial])
  })
}

async function cached(scene, { ctx, req, options }) {
  // Check original visual inputs first. No decoded intermediates, fonts or
  // models need to be prepared when the encoded picture is already intact.
  const picture = { ...scene.stage, audio: [] }
  const whole = hash(JSON.stringify([ctx.tool, options, await fingerprint(picture, ctx.ids)]))
  const { range } = scene
  const key = range ? hash(JSON.stringify([whole, range, req.action])) : whole
  const path = join(ctx.cache, key + '.mp4')
  let reused = false
  const result = await cachedFile(path, async (partial) => {
    const previous = join(ctx.cache, whole + '.mp4')
    // A draft can also cut a preview from a full-scene encode. Masters
    // always use source pixels, even if a draft happens to be the same size.
    if (range && req.action === 'draft' && req.encoder !== 'videotoolbox' && (await intact(previous))) {
      await run('ffmpeg', [
        '-nostdin',
        '-v',
        'error',
        '-ss',
        range.from / picture.fps,
        '-i',
        previous,
        '-frames:v',
        range.to - range.from,
        '-c:v',
        'libx264',
        '-preset',
        'veryfast',
        '-crf',
        23,
        '-movflags',
        '+faststart',
        partial,
      ])
      reused = true
    } else if (req.action !== 'draft' && canDirectPipe(picture)) {
      await renderDirectPipe(
        { ...scene, stage: picture },
        {
          ctx,
          range,
          target: partial,
          encode: {
            encoder: req.encoder ?? 'x264',
            preset: req.speed ?? 'medium',
            crf: req.crf ?? { master: 14, share: 21, social: 19 }[req.preset] ?? 16,
          },
        },
      )
    } else {
      const file = await materialize({ ...scene, stage: picture }, { ctx })
      const bounds = range ? ['--from', range.from, '--to', range.to] : []
      await native(['stage', file, '--out', partial, ...options, ...bounds])
    }
  })
  const summary = {
    name: scene.name,
    frames: frameCount(picture),
    range,
    cached: result.cached || reused,
    key,
  }
  if (req.json && !req.quiet) emit({ event: 'scene', ...summary })
  return { path, summary }
}

async function strictReview(ctx, req) {
  const issues = await review(ctx, { ...req, report_only: true })
  if (!issues.passed) fail('Review failed', { code: 'review_failed', diagnostics: issues.diagnostics })
}
async function render(ctx, req) {
  let scenes = select(ctx, req.scene)
  const single = req.frame != null || req.mark != null
  const output = destination(req.out ?? (req.action === 'draft' ? 'draft.mp4' : 'film.mp4'), {
    project: ctx,
    ext: single ? '.png' : '.mp4',
  })
  if (single) {
    const { scene, index } = locate(scenes, req)
    if (req.strict) await strictReview(ctx, { ...req, scene: scene.name })
    const image = await still(scene, { ctx, frame: index })
    const temp = mkdtempSync(join(dirname(output), '.still-'))
    try {
      const partial = join(temp, 'still.png')
      copyFileSync(image.path, partial)
      renameSync(partial, output)
    } finally {
      rmSync(temp, { force: true, recursive: true })
    }
    return {
      event: 'done',
      output,
      scene: scene.name,
      cached: image.cached,
      frame: index,
      absolute_frame: index + scene.start,
    }
  }
  const count = scenes.at(-1).end - scenes[0].start
  const start = req.from ?? 0,
    end = req.to ?? count
  check(start >= 0 && start < end && end <= count, 'Range must lie in 0..' + count)
  const first = scenes[0].start + start,
    last = scenes[0].start + end
  scenes = scenes.filter((s) => s.start < last && s.end > first)
  if (req.strict) await strictReview({ ...ctx, scenes }, req)
  const scale = req.action === 'draft' ? scaleFor(ctx.film) : 1
  const options = [
    '--scale',
    scale,
    '--encoder',
    req.encoder ?? 'x264',
    '--preset',
    req.action === 'draft' ? 'veryfast' : (req.speed ?? 'medium'),
    '--crf',
    req.action === 'draft' ? 23 : (req.crf ?? { master: 14, share: 21, social: 19 }[req.preset] ?? 16),
  ]
  for (const scene of scenes) scene.stage.audio?.forEach(media.validateClip)
  const cuts = cutsIn(scenes)
  const trim = first - scenes[0].start
  const frames = end - start
  const film = {
    ...ctx.film,
    scenes: scenes.map((scene) => {
      const from = Math.max(0, first - scene.start)
      const to = Math.min(last, scene.end) - scene.start
      return from === 0 && to === scene.end - scene.start ? scene : { ...scene, range: { from, to } }
    }),
  }
  const work = mkdtempSync(join(dirname(output), '.export-'))
  try {
    const final = join(work, 'joined.mp4')
    const [pictures, score] = await parallel([
      async () => {
        const results = []
        for (const scene of film.scenes) results.push(await cached(scene, { ctx, req, options }))
        return results
      },
      () => media.mixdown(film, { ...ctx, output, offset: scenes[0].start / film.fps }),
    ])
    const result = await media.finish(film, {
      ...ctx,
      parts: pictures.map((p) => p.path),
      score,
      output: final,
    })
    const selectedCuts = cuts.filter((c) => c > trim && c < trim + frames).map((c) => c - trim)
    const qc = req.strict
      ? await quality(ctx, { path: final, frames, cuts: selectedCuts, audio: result.audio, scale })
      : undefined
    renameSync(final, output)
    return {
      event: 'done',
      output,
      frames,
      qc,
      fps: film.fps,
      cuts: selectedCuts,
      audio: result.audio,
      score_cached: score?.cached,
      scenes: pictures.map((p) => p.summary),
    }
  } finally {
    rmSync(work, { force: true, recursive: true })
  }
}
async function dispatch(req, temp) {
  if (req.action === 'ingest') return ingest(req)
  if (req.action === 'verify') return verify(req.path)
  if (req.action === 'sound') return media.soundReport(resolve(req.path))
  if (req.action === 'beats') return media.beats(resolve(req.path))
  // Probe the renderer while Node reads and compiles the authored project.
  const draws =
    ['export', 'draft', 'variants'].includes(req.action) || (req.action === 'diff' && req.out)
  const [tool, ctx] = await Promise.all([
    draws ? renderer() : undefined,
    load(
      req.path ?? req.before,
      req.action === 'diff' ? { ...req, retime: [], aspect: null, variant: null } : req,
    ),
  ])
  ctx.tool = tool
  media.validateMix(ctx.film.mix)
  ctx.film.audio?.forEach(media.validateClip)
  ctx.temp = temp
  ctx.ids = new Map()
  mkdirSync(ctx.cache, { recursive: true })
  switch (req.action) {
    case 'diff':
      return compare(req, { ctx, still, run })
    case 'variants':
      return variations(req, { ctx, still, run })
    case 'inspect':
      return inspect(ctx)
    case 'qc':
      return quality(ctx, {
        path: req.video,
        contact: req.contact_sheet,
        audio: ctx.film.audio?.length || ctx.scenes.some((s) => s.stage.audio?.length),
      })
    case 'review':
      return review(ctx, req)
    case 'explain':
      return explain(ctx, req)
    case 'draft':
    case 'export':
      return render(ctx, req)
    case 'pack': {
      await inspect(ctx)
      const packedFilm = structuredClone(ctx.film)
      for (const [i, entry] of packedFilm.scenes.entries()) {
        await producers(entry.stage, { ctx, scene: ctx.scenes[i], metadata: false })
      }
      return freeze({ ...ctx, film: packedFilm }, req.out)
    }
    default:
      fail('Unknown action ' + req.action)
  }
}
export async function execute(req) {
  const temp = mkdtempSync(join(tmpdir(), 'studio-run-'))
  try {
    return { version: 1, ...(await dispatch(req, temp)) }
  } finally {
    rmSync(temp, { recursive: true, force: true })
  }
}
async function main() {
  const req = read(new URL('./request.json', import.meta.url))
  if (req.args) Object.assign(req, req.args)
  const log = console.log
  console.log = console.error
  try {
    check(Number(process.versions.node.split('.')[0]) >= 24, 'Film projects require Node.js 24+')
    if (req.action === 'mcp') {
      const { serve } = await import('./mcp.mjs')
      return await serve(req, { execute, run })
    }
    const result = await execute(req)
    if (req.json) emit(result)
    else log(JSON.stringify(result, null, 2))
    if (req.strict && result.passed === false) process.exitCode = 1
  } catch (e) {
    const { path, choices, report, diagnostics } = e
    const detail = {
      path,
      choices,
      report,
      diagnostics,
      version: 1,
      event: 'error',
      code: e.code ?? 'invalid_film',
      message: e.message ?? String(e),
    }
    if (req.json) console.error(JSON.stringify(detail))
    else {
      console.error('error: ' + detail.message)
      for (const d of diagnostics ?? [])
        console.error(
          (d.scene ?? 'film') + ' #' + d.absolute_frame + ' ' + d.code + ' ' + d.path + ' ' + d.message,
        )
    }
    process.exitCode = 1
  }
}
if (process.env.STUDIO_WARM_WORKER !== '1') await main()
