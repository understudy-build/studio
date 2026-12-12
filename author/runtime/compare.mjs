import { join } from 'node:path'
import { destination, check, fingerprint, normalized, load, select } from './files.mjs'
import { writeFileSync } from 'node:fs'

// Preserve native key interpolation and sampled track frame rates in a frozen film.
function transform(track, fn) {
  if (typeof track === 'number') return fn(track)
  if (Array.isArray(track)) return track.map((v) => (Array.isArray(v) ? [v[0], fn(v[1])] : fn(v)))
  return { ...track, frames: track.frames.map(fn) }
}
function vary(scene, kind) {
  const camera = scene.stage.camera
  if (kind === 'orbit') camera.azimuth_deg = transform(camera.azimuth_deg ?? 0, (v) => v + 14)
  else camera.distance = transform(camera.distance, (v) => v * (kind === 'wide' ? 1.34 : 0.7))
}

function label(stage, caption) {
  const h = stage.height,
    w = stage.width,
    size = Math.max(9, Math.min(h * 0.039, w * 0.036))
  stage.overlay ??= []
  stage.overlay.push(
    { type: 'rect', color: '#101218', opacity: 0.93, rect: [0, h - size * 2, w, size * 2] },
    {
      type: 'text',
      rise: { at: -1 },
      text: caption.slice(0, 39),
      center: [w / 2, h - size],
      font: {
        family: 'Helvetica Neue,Arial,DejaVu Sans,sans-serif',
        size,
        weight: 600,
        color: '#f5f6ff',
      },
    },
  )
}

async function grid(items, { ctx, out, cols, native, materialize, run }) {
  const output = destination(out, { project: ctx, ext: '.png' })
  const images = []
  for (const [i, { scene, caption, frame }] of items.entries()) {
    const stage = structuredClone((await materialize(scene, ctx)).stage)
    label(stage, caption)
    const file = join(ctx.temp, 'card-' + i + '.json')
    writeFileSync(file, JSON.stringify(stage))
    const png = join(ctx.temp, 'card-' + i + '.png')
    const scale = Math.min(1, 1200 / Math.max(stage.width, stage.height))
    native([
      'stage',
      file,
      '--frame',
      frame,
      '--scale',
      Math.min(1, Math.max(scale, 64 / Math.min(stage.width, stage.height))),
      '--out',
      png,
    ])
    images.push(png)
  }
  run(process.env.STUDIO_BIN, ['sheet', ...images, '-o', output, '--cols', cols, '--tile-width', 640])
  return output
}

export async function variations(req, env) {
  const { ctx } = env
  check(
    req.camera.length >= 1 &&
      req.camera.length <= 3 &&
      new Set(req.camera).size === req.camera.length &&
      req.camera.every((v) => ['wide', 'macro', 'orbit'].includes(v)),
    'Choose distinct treatments from wide, macro and orbit',
  )
  const items = []
  const chosen = select(ctx, req.scene)
  check(chosen.length <= 12, 'Select a scene to compare more than 12 scenes')
  const films = await Promise.all(
    req.camera.map((camera) => load(req.path, { ...req, treatment: camera })),
  )
  for (const original of chosen) {
    if (req.mark)
      check(Object.hasOwn(original.marks, req.mark), 'Unknown mark ' + req.mark + ' in ' + original.name)
    const frame = req.mark
      ? original.marks[req.mark]
      : (Object.values(original.marks)[0] ?? Math.floor((original.end - original.start) / 2))
    for (const [i, film] of films.entries()) {
      const scene = select(film, original.name)[0]
      if (!film.varied) vary(scene, req.camera[i])
      items.push({ scene, caption: req.camera[i] + ' / ' + scene.name, frame })
    }
  }
  const output = await grid(items, { ...env, out: req.out, cols: req.camera.length })
  return { output, samples: items.map(({ caption, frame }) => ({ caption, frame })) }
}
function changedFields(before, after) {
  return [...new Set([...Object.keys(before), ...Object.keys(after)])].filter(
    (k) => JSON.stringify(before[k]) !== JSON.stringify(after[k]),
  )
}
export async function compare(req, env) {
  const { ctx } = env
  const other = await load(req.after ?? req.before, req)
  const left = new Map(ctx.scenes.map((s) => [s.name, s]))
  const right = new Map(other.scenes.map((s) => [s.name, s]))
  const changes = [],
    items = []
  for (const name of new Set([...left.keys(), ...right.keys()])) {
    const a = left.get(name),
      b = right.get(name)
    if (!a || !b) {
      changes.push({ name, kind: a ? 'removed' : 'added' })
      continue
    }
    const fields = changedFields(await normalized(a.stage), await normalized(b.stage))
    if (a.start !== b.start) fields.push('start')
    const marks = changedFields(a.marks, b.marks).map((mark) => ({
      mark,
      before: a.marks[mark] ?? null,
      after: b.marks[mark] ?? null,
    }))
    if (marks.length) fields.push('marks')
    if (fields.length) {
      changes.push({
        name,
        kind: 'changed',
        fields,
        marks,
        before: [a.start, a.end],
        after: [b.start, b.end],
      })
      // Compare both sides of the edit on the same local clock. A later scene that
      // merely rippled forward has no changed pixels to put in the sheet.
      if (fields.every((k) => k === 'start')) continue
      const times = marks.length
        ? [...new Set(marks.flatMap((m) => [m.before, m.after]).filter((f) => f != null))].slice(0, 2)
        : [Math.floor(Math.min(a.end - a.start, b.end - b.start) / 2)]
      for (const frame of times) {
        if (items.length >= 16) break
        for (const [scene, side] of [
          [a, 'Before'],
          [b, 'After'],
        ]) {
          const index = Math.min(frame, scene.end - scene.start - 1)
          items.push({ scene, frame: index, caption: side + ' / ' + name + ' / ' + index })
        }
      }
    }
  }
  const audio = async (p) => fingerprint({ surfaces: [], audio: p.film.audio ?? [], mix: p.film.mix })
  const mixChanged = (await audio(ctx)) !== (await audio(other))
  const result = {
    changed: !!changes.length || mixChanged,
    mix_changed: mixChanged,
    changes,
    frames: [ctx.frames, other.frames],
  }
  if (req.out) {
    for (const src of other.sources) ctx.sources.add(src)
    if (!items.length)
      for (const [scene, side] of [
        [ctx.scenes[0], 'Before'],
        [other.scenes[0], 'After'],
      ])
        items.push({
          scene,
          frame: Math.floor((scene.end - scene.start) / 2),
          caption: side + ' / ' + scene.name,
        })
    result.output = await grid(items, { ...env, out: req.out, cols: 2 })
  }
  return result
}
