import { ingest } from './ingest.mjs'
import { models } from './model.mjs'
import { compare, variations } from './compare.mjs'
import { execFileSync } from 'node:child_process'
import {
  existsSync,
  readFileSync,
  mkdtempSync,
  renameSync,
  rmSync,
  mkdirSync,
  copyFileSync,
} from 'node:fs'
import { resolve, join, dirname } from 'node:path'
import { tmpdir } from 'node:os'
import {
  atomic,
  check,
  destination,
  digest,
  fail,
  fingerprint,
  frameCount,
  freeze,
  hash,
  load,
  read,
  select,
  verify,
} from './files.mjs'
import * as media from './media.mjs'

const binary = process.env.STUDIO_BIN
const emit = (value) => process.stdout.write(JSON.stringify({ version: 1, ...value }) + '\n')
export function run(bin, args) {
  try {
    return execFileSync(bin, args.map(String), {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
      maxBuffer: 24 * 1024 * 1024,
    })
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
    fail(last ?? e.message, { code: e.code ?? 'tool_failure' })
  }
}
function native(args) {
  const output = run(binary, [...args, '--json']).trim()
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

async function materialize(scene, ctx) {
  if (scene.native) return scene.native
  const source = structuredClone(scene.stage)
  await models(source, ctx.cache)
  const stage = await media.prepare(source, ctx)
  stage.audio = await media.nativeAudio(stage.audio, ctx)
  const file = join(ctx.temp, scene.start + '.json')
  atomic(file, JSON.stringify(stage))
  scene.native = { file, stage }
  return scene.native
}
async function inspect(ctx) {
  const scenes = [],
    warnings = []
  for (const entry of ctx.scenes) {
    const { name, start, end, marks } = entry
    const { file } = await materialize(entry, ctx)
    const result = native(['inspect', file])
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
    warnings.push(...native(['inspect', score]).warnings.map((message) => ({ scope: 'film', message })))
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
  const { report } = native(['qc', resolve(path), '--stage', file, ...sheet])
  const width = scaledLength(ctx.film.width, scale)
  const height = scaledLength(ctx.film.height, scale)
  if (report.width !== width || report.height !== height)
    fail('Expected ' + width + 'x' + height + ' but received ' + report.width + 'x' + report.height, {
      code: 'wrong_dimensions',
    })
  const sound = await media.soundReport(resolve(path))
  if (audio && !sound.has_audio) fail('Expected an audio stream', { code: 'missing_audio' })
  if (audio && Math.abs(sound.duration_sec - frames / ctx.film.fps) > 0.1)
    fail('The audio and picture durations differ by more than 100 ms', { code: 'audio_duration' })
  return { ...report, sound, planned_cuts: cuts }
}
async function explain(ctx, req) {
  const { scene, index } = locate(select(ctx, req.scene), req)
  const { file } = await materialize(scene, ctx)
  const info = native(['explain', file, '--frame', index, ...motion(req)])
  const absolute_frame = scene.start + index
  const global_audio = []
  const score = await soundtrack(ctx)
  if (score) {
    const result = native(['explain', score, '--frame', absolute_frame])
    global_audio.push(...result.audio)
    info.diagnostics.push(...result.diagnostics.map((d) => ({ ...d, scope: 'film' })))
  }
  return {
    ...info,
    scene: scene.name,
    absolute_frame,
    absolute_seconds: absolute_frame / ctx.film.fps,
    marks: scene.marks,
    global_audio,
    mix: ctx.film.mix,
  }
}
function sheet(files, out) {
  if (files.length === 1) copyFileSync(files[0], out)
  else
    run(binary, [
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
    const result = native(['review', score, '--report-only', '--limit', 1])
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
  const scans = new Map()
  if (scenes.length > limit) {
    const problems = []
    for (const [i, scene] of scenes.entries()) {
      const { file } = await materialize(scene, ctx)
      const scan = native([
        'review',
        file,
        '--report-only',
        '--limit',
        1,
        ...cues(scene, req),
        ...motion(req),
      ])
      scans.set(i, scan)
      if (scan.diagnostics.length) problems.push(i)
    }
    const selected = [...new Set([...problems, ...visible])].slice(0, limit)
    visible.clear()
    selected.forEach((i) => visible.add(i))
  }
  let budget = limit
  for (const [i, scene] of scenes.entries()) {
    const { file } = await materialize(scene, ctx)
    const sampled = visible.has(i)
    const show = !!output && sampled
    const n = visible.has(i) ? Math.floor(budget / visible.size) : 1
    if (visible.delete(i)) budget -= n
    const out = join(ctx.temp, i + '.png')
    const report =
      !show && scans.has(i)
        ? scans.get(i)
        : native([
            'review',
            file,
            '--limit',
            n,
            '--label=' + (req.label ?? scene.name),
            ...cues(scene, req),
            ...motion(req),
            ...(show ? ['--out', out] : ['--report-only']),
          ])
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
      sheet(files, partial)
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

async function cached(scene, { ctx, req, options, tool }) {
  const { stage } = await materialize(scene, ctx)
  const picture = { ...stage, audio: [] }
  const key = hash(JSON.stringify([tool, options, await fingerprint(picture)]))
  const path = join(ctx.cache, key + '.mp4')
  const checksum = path + '.sha256'
  const hit =
    existsSync(path) && existsSync(checksum) && readFileSync(checksum, 'utf8') === (await digest(path))
  if (!hit) {
    const source = join(ctx.temp, key + '.json')
    atomic(source, JSON.stringify(picture))
    const scratch = mkdtempSync(join(ctx.cache, 'encode-'))
    try {
      const partial = join(scratch, 'scene.mp4')
      native(['stage', source, '--out', partial, ...options])
      const checksumValue = await digest(partial)
      renameSync(partial, path)
      atomic(checksum, checksumValue)
    } finally {
      rmSync(scratch, { recursive: true, force: true })
    }
  }
  const summary = { name: scene.name, frames: frameCount(stage), cached: hit, key }
  if (req.json && !req.quiet) emit({ event: 'scene', ...summary })
  return { path, summary }
}

async function strictReview(ctx, req) {
  const issues = await review(ctx, { ...req, report_only: true })
  if (!issues.passed) fail('Review failed', { code: 'review_failed', diagnostics: issues.diagnostics })
}
async function render(ctx, req) {
  let scenes = select(ctx, req.scene)
  const still = req.frame != null || req.mark != null
  const output = destination(req.out ?? (req.action === 'draft' ? 'draft.mp4' : 'film.mp4'), {
    project: ctx,
    ext: still ? '.png' : '.mp4',
  })
  if (still) {
    const { scene, index } = locate(scenes, req)
    if (req.strict) await strictReview(ctx, { ...req, scene: scene.name })
    const { file } = await materialize(scene, ctx)
    const temp = mkdtempSync(join(dirname(output), '.still-'))
    try {
      const partial = join(temp, 'still.png')
      native(['stage', file, '--frame', index, '--out', partial])
      renameSync(partial, output)
    } finally {
      rmSync(temp, { force: true, recursive: true })
    }
    return {
      event: 'done',
      output,
      scene: scene.name,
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
  const tool = [await digest(binary), run('ffmpeg', ['-version']).split('\n')[0]]
  const parts = [],
    summaries = [],
    cuts = cutsIn(scenes)
  let total = 0
  for (const scene of scenes) {
    const result = await cached(scene, { ctx, req, options, tool })
    parts.push(result.path)
    summaries.push(result.summary)
    total += result.summary.frames
  }
  const work = mkdtempSync(join(dirname(output), '.export-'))
  try {
    const full = join(work, 'joined.mp4')
    const film = { ...ctx.film, scenes }
    const result = await media.finish(film, {
      ...ctx,
      parts,
      output: full,
      offset: scenes[0].start / film.fps,
    })
    const frames = end - start
    const trim = first - scenes[0].start
    let final = full
    if (frames !== total) {
      final = join(work, 'excerpt.mp4')
      const audio = result.audio
        ? [
            '-af',
            `atrim=start=${trim / film.fps}:end=${(trim + frames) / film.fps},asetpts=PTS-STARTPTS`,
            '-c:a',
            'aac',
            '-b:a',
            '192k',
          ]
        : []
      run('ffmpeg', [
        '-nostdin',
        '-v',
        'error',
        '-i',
        full,
        '-vf',
        `trim=start_frame=${trim}:end_frame=${trim + frames},setpts=PTS-STARTPTS`,
        '-c:v',
        'libx264',
        '-preset',
        'fast',
        '-crf',
        options.at(-1),
        ...audio,
        '-movflags',
        '+faststart',
        final,
      ])
    }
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
      scenes: summaries,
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
  const ctx = await load(
    req.path ?? req.before,
    req.action === 'diff' ? { ...req, retime: [], aspect: null, variant: null } : req,
  )
  media.validateMix(ctx.film.mix)
  ctx.film.audio?.forEach(media.validateClip)
  ctx.temp = temp
  mkdirSync(ctx.cache, { recursive: true })
  switch (req.action) {
    case 'diff':
      return compare(req, { ctx, native, materialize, run })
    case 'variants':
      return variations(req, { ctx, native, materialize, run })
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
    case 'pack':
      await inspect(ctx)
      return freeze(ctx, req.out)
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
await main()
