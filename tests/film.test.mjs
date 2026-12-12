import { test } from 'node:test'
import assert from 'node:assert/strict'
import { existsSync, readFileSync, readdirSync, renameSync, rmSync, writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { project } from './cli.mjs'

function film(t) {
  const env = project(t, { duration_sec: 0.5 })
  const { scene, studio, write, cwd } = env
  const cut = {
    version: 1,
    width: 128,
    height: 128,
    fps: 24,
    scenes: [
      { name: 'lead', marks: { enter: 3 }, stage: { ...scene, background: '#009922' } },
      { name: 'end', stage: { ...scene, background: '#990000' } },
    ],
  }
  const events = (...args) =>
    studio(...args, '--json')
      .trim()
      .split('\n')
      .map(JSON.parse)
  const run = (...args) => events(...args).at(-1)
  function reject(code, ...args) {
    assert.throws(
      () => run(...args),
      (err) => {
        const report = JSON.parse(err.stderr.toString().trim().split('\n').at(-1))
        assert.equal(report.code, code, JSON.stringify(report))
        return true
      },
    )
  }
  const save = () => write('film.json', cut)
  save()
  return { ...env, cut, events, run, reject, save, path: (file) => join(cwd, file) }
}

test('scene cache survives score changes and repairs corrupted entries before joining excerpts', (t) => {
  const { cut, run, path, save, count, events, reject } = film(t)
  const draft = () => events('draft', 'film.json', '--strict')
  const first = draft()
  assert.deepEqual(
    first.map((e) => e.event),
    ['scene', 'scene', 'done'],
  )
  assert.deepEqual(
    first.map((e) => e.cached),
    [false, false, undefined],
  )
  assert.deepEqual(first.at(-1).cuts, [12])
  assert.equal(count('draft.mp4'), 24)
  assert.deepEqual(run('qc', 'draft.mp4', '--film', 'film.json').planned_cuts, [12])
  cut.audio = [{ src: 'sfx:chime', at: 0.25, bus: 'music' }]
  save()
  reject('missing_audio', 'qc', 'draft.mp4', '--film', 'film.json')
  const remix = draft()
  assert.deepEqual(
    remix.map((e) => e.cached),
    [true, true, undefined],
  )
  assert.equal(remix.at(-1).audio, true)
  const frame = run('explain', 'film.json', '--scene', 'end', '--frame', '0')
  assert.equal(frame.absolute_frame, 12)
  assert.equal(frame.global_audio[0].elapsed_sec, 0.25)
  cut.scenes[0].stage.background = '#000099'
  save()
  const third = draft()
  assert.deepEqual(
    third.map((e) => e.cached),
    [false, true, undefined],
  )
  writeFileSync(path('.studio/' + third[1].key + '.mp4'), 'damaged')
  const excerpt = run('draft', 'film.json', '--from', '9', '--to', '14', '--out', 'piece.mp4')
  assert.deepEqual(
    excerpt.scenes.map((e) => e.cached),
    [true, false],
  )
  assert.equal(count('piece.mp4'), 5)
  assert.deepEqual(excerpt.cuts, [3])
  const end = run('render', 'film.json', '--scene', 'end', '--out', 'end.mp4')
  assert.equal(end.frames, 12)
  assert.equal(count('end.mp4'), 12)
})

test('a range renders on the original clock and reuses only the requested picture and score', (t) => {
  const { cut, run, path, save, count, ffmpeg, rgb } = film(t)
  cut.audio = [{ src: 'sfx:click', at: 0.5 }]
  cut.scenes[0].stage.overlay = [
    {
      type: 'rect',
      color: '#0000ff',
      rect: [0, 0, 128, 128],
      opacity: Array.from({ length: 12 }, (_, i) => (i >= 10 ? 1 : 0)),
    },
  ]
  save()
  const render = () => run('export', 'film.json', '--from', '9', '--to', '14', '-o', 'cut.mp4')
  const cold = render()
  assert.equal(cold.score_cached, false)
  assert.deepEqual(
    cold.scenes.map((s) => s.range),
    [
      { from: 9, to: 12 },
      { from: 0, to: 2 },
    ],
  )
  for (const scene of cold.scenes) {
    assert.equal(count('.studio/' + scene.key + '.mp4'), scene.range.to - scene.range.from)
  }
  assert.equal(count('cut.mp4'), 5)
  const pixels = rgb('cut.mp4')
  assert.equal(pixels.length, 5 * 128 * 128 * 3)
  const channel = (frame, i) => pixels[frame * 128 * 128 * 3 + 3 * (128 * 64 + 64) + i]
  assert.ok(channel(0, 1) > 110 && channel(1, 2) > 200 && channel(3, 0) > 110)
  const sound = () => ffmpeg('-i', 'cut.mp4', '-ac', '1', '-ar', '8000', '-f', 's16le', '-')
  const audio = sound()
  const peak = (start) =>
    Math.max(...Array.from({ length: 200 }, (_, i) => Math.abs(audio.readInt16LE((start + i) * 2))))
  assert.ok(peak(300) < 80 && peak(1000) > 500)
  const again = render()
  assert.equal(again.score_cached, true)
  assert.ok(again.scenes.every((s) => s.cached))
  assert.deepEqual(sound(), audio)
  const full = run('export', 'film.json', '-o', 'all.mp4')
  assert.ok(full.scenes.every((s) => !s.cached))
  assert.equal(full.score_cached, true)
  assert.equal(count('all.mp4'), 24)
  const score = readdirSync(path('.studio/media')).find((file) => file.endsWith('.m4a'))
  writeFileSync(path('.studio/media/' + score), 'damaged')
  assert.equal(render().score_cached, false)
  assert.deepEqual(sound(), audio)
  cut.mix = { effects: 0 }
  save()
  const silent = render()
  assert.equal(silent.score_cached, false)
  assert.ok(silent.scenes.every((s) => s.cached))
  assert.ok(sound().every((byte) => byte === 0))
})

test('warm stills and mixes follow edits to the source files in place', (t) => {
  const { cut, run, save, path, ffmpeg, rgb, reject } = film(t)
  const tone = (hz) =>
    ffmpeg('-y', '-f', 'lavfi', '-i', 'sine=frequency=' + hz + ':duration=0.5', 'bed.wav')
  const swatch = (color) =>
    writeFileSync(
      path('tile.svg'),
      '<svg width="128" height="128" xmlns="http://www.w3.org/2000/svg"><rect fill="' +
        color +
        '" width="128" height="128"/></svg>',
    )
  cut.scenes[0].stage.surfaces = [
    { name: 'tile', position: [0, 0, 0], size: [3, 3], textures: [{ src: 'tile.svg' }] },
  ]
  cut.scenes[0].stage.audio = [{ src: 'bed.wav' }]
  tone(400)
  swatch('#ff0000')
  save()
  const still = () => run('export', 'film.json', '--mark', 'enter', '-o', 'here.png')
  assert.equal(still().cached, false)
  const red = rgb('here.png')
  assert.equal(still().cached, true)
  const png = readdirSync(path('.studio')).find((file) => file.endsWith('.png'))
  writeFileSync(path('.studio/' + png), 'damaged')
  assert.equal(still().cached, false)
  assert.deepEqual(rgb('here.png'), red)
  const draft = () => run('draft', 'film.json')
  assert.equal(draft().score_cached, false)
  swatch('#0000ff')
  assert.equal(still().cached, false)
  assert.notDeepEqual(rgb('here.png'), red)
  const painted = draft()
  assert.equal(painted.score_cached, true)
  assert.deepEqual(
    painted.scenes.map((s) => s.cached),
    [false, true],
  )
  const movie = () => readFileSync(path('draft.mp4'))
  const before = movie()
  tone(800)
  const changed = draft()
  assert.equal(changed.score_cached, false)
  assert.ok(changed.scenes.every((s) => s.cached))
  assert.notDeepEqual(movie(), before)
  const valid = movie()
  cut.scenes[0].stage.audio[0].volume = -1
  save()
  reject('invalid_media', 'draft', 'film.json')
  assert.deepEqual(movie(), valid)
})

test('QC measures a jump with unchanged mean luma and keeps sampling beyond the last sheet tile', (t) => {
  const { run, ffmpeg, path, reject } = film(t)
  const swap = (at) =>
    ffmpeg(
      '-y',
      '-f',
      'lavfi',
      '-i',
      'color=black:s=128x128:r=24:d=1',
      '-vf',
      "drawbox=x=0:w=64:h=128:color=white:t=fill,hflip=enable='gte(n," + at + ")'",
      '-c:v',
      'libx264',
      '-crf',
      '0',
      'swap.mp4',
    )
  const check = ['qc', 'swap.mp4', '--film', 'film.json', '--contact-sheet', 'tiles.png']
  swap(12)
  const result = run(...check)
  assert.ok(existsSync(path('tiles.png')))
  assert.equal(result.cuts[0].frame, 12)
  assert.ok(result.cuts[0].diff_yavg > 200 && result.cuts[0].luma_step < 0.01)
  swap(22)
  reject('qc_failed', ...check)
})

test('an authored revision packs and moves without the authoring code, then detects tampering', (t) => {
  const { run, reject, path, studio } = film(t)
  run('pack', 'film.json', '-o', 'base')
  assert.equal(run('diff', 'film.json', 'base/film.json').changed, false)
  studio('init', 'source')
  run('pack', 'source/technical.ts', '--retime', 'send.press=3.5', '-o', 'frozen')
  const diff = run('diff', 'source/technical.ts', 'frozen/film.json', '--out', 'compare.png')
  assert.deepEqual(diff.changes[0].marks[0], { mark: 'press', before: 90, after: 105 })
  assert.deepEqual(
    run('diff', 'source/technical.ts', '--retime', 'send.press=3.5').changes,
    diff.changes,
  )
  assert.ok(diff.changes[0].fields.includes('marks'))
  assert.equal(diff.frames[1] - diff.frames[0], 15)
  assert.ok(existsSync(path('compare.png')))
  const lenses = run('variants', 'source/technical.ts', '-o', 'lenses.png')
  assert.deepEqual(
    lenses.samples.map((s) => s.frame),
    [90, 90, 90],
  )
  rmSync(path('source'), { recursive: true })
  renameSync(path('frozen'), path('moved'))
  assert.equal(run('verify', 'moved').passed, true)
  const late = run('export', 'moved/film.json', '--strict', '--mark', 'press', '-o', 'press.png')
  assert.equal(late.absolute_frame, 105)
  const src = JSON.parse(readFileSync(path('moved/film.json'))).scenes[0].stage.surfaces[0].textures[0]
    .src
  writeFileSync(path('moved/' + src), 'damaged')
  reject('checksum_mismatch', 'verify', 'moved')
  reject('output_exists', 'pack', 'film.json', '-o', 'base')
})

test('strict reviews catch unsampled scenes and leave previous exports untouched', (t) => {
  const { cut, run, path, reject, save } = film(t)
  cut.scenes[1].stage.overlay = [{ type: 'cursor', opacity: 0, x: 60, y: 40, clicks: [{ at: 0.25 }] }]
  save()
  const review = run('review', 'film.json', '--report-only', '--limit', '1')
  assert.deepEqual(review.frames, [18])
  assert.equal(review.diagnostics[0].scene, 'end')
  assert.equal(review.diagnostics[0].absolute_frame, 18)
  writeFileSync(path('film.mp4'), 'previous movie')
  reject('review_failed', 'export', 'film.json', '--strict')
  assert.equal(readFileSync(path('film.mp4'), 'utf8'), 'previous movie')
  reject('unknown_scene', 'export', 'film.json', '--scene', 'gone')
  reject('frame_out_of_range', 'explain', 'film.json', '--frame', '24')
  reject('arguments', 'export', 'film.json', '--from', '1', '--frame', '5', '-o', 'frame.png')
  cut.scenes[1].name = 'lead'
  save()
  reject('invalid_film', 'review', 'film.json')
  cut.scenes[1].name = 'end'
  cut.scenes[0].stage.scenes = []
  save()
  reject('invalid_film', 'inspect', 'film.json')
})

test('imported OBJ depth, material names, negative indices and transparency survive real rendering', (t) => {
  const { cut, run, save, path, rgb, reject } = film(t)
  const obj = [
    'v -1 -1 .2',
    'v 1 -1 .2',
    'v 0 1 .2',
    'v -1 -1 -.2',
    'v 1 -1 -.2',
    'v 0 1 -.2',
    'vn 0 0 1',
    'usemtl near',
    'f 1//-1 2//-1 3//-1',
    'usemtl far',
    'f -3 -2 -1',
  ]
  const texture = {
    src: 'object.obj',
    model: {
      resolution: 128,
      yaw: [0, 180],
      pitch: 0,
      materials: { near: { color: '#ff0000' }, far: { color: '#0000ff' } },
    },
  }
  cut.scenes[0].stage.surfaces = [
    { name: 'mesh', size: [2, 2], position: [0, 0, 0], textures: [texture] },
  ]
  save()
  writeFileSync(path(texture.src), obj.join('\n'))
  const frame = (n) => {
    run('export', 'film.json', '--frame', String(n), '-o', 'still.png')
    const bytes = rgb('still.png')
    assert.ok(bytes[1] > bytes[0] + 50)
    const offset = 3 * (64 * 128 + 64)
    return Array.from(bytes.subarray(offset, offset + 3))
  }
  const [front, , back] = frame(0)
  assert.ok(front > back + 90)
  const [red, , blue] = frame(11)
  assert.ok(blue > red + 90)
  writeFileSync(path(texture.src), obj.join('\n') + '\nf -7 2 3')
  reject('invalid_film', 'inspect', 'film.json')
})

test('review reports invalid global scores before rendering and limits the evidence budget', (t) => {
  const { run, reject, cut, save } = film(t)
  cut.audio = [{ src: 'missing.wav', at: 0.25, bus: 'music' }]
  save()
  const report = run('review', 'film.json', '--report-only')
  assert.equal(report.passed, false)
  assert.equal(report.diagnostics[0].code, 'audio_missing')
  assert.equal(report.diagnostics[0].scope, 'film')
  reject('review_failed', 'export', 'film.json', '--strict')
  cut.audio = [{ src: 'sfx:note:H9' }]
  save()
  reject('invalid_media', 'inspect', 'film.json')
})

test('scene marks are visible in the review plan and commanded frames can join them', (t) => {
  const { run, reject } = film(t)
  const result = run(
    'review',
    'film.json',
    '--scene',
    'lead',
    '--report-only',
    '--limit',
    '2',
    '--cue',
    '8',
  )
  assert.deepEqual(result.frames, [3, 8])
  reject('usage', 'review', 'film.json', '--scene', 'lead', '--report-only', '--cue', '12')
})

test('QC catches a portrait delivery swapped for a wide cut and an audio track that cuts out early', (t) => {
  const { run, ffmpeg, reject, cut, save } = film(t)
  for (const entry of cut.scenes) entry.stage.width = 256
  cut.width = 256
  cut.audio = [{ src: 'sfx:note:A2', at: 0 }]
  save()
  for (const [name, size] of [
    ['portrait', '128x256'],
    ['short', '256x128'],
  ]) {
    ffmpeg(
      '-f',
      'lavfi',
      '-i',
      'color=s=' + size + ':r=24:d=1',
      '-f',
      'lavfi',
      '-i',
      'sine=duration=0.25',
      '-c:v',
      'libx264',
      '-c:a',
      'aac',
      name + '.mp4',
    )
  }
  reject('wrong_dimensions', 'qc', 'portrait.mp4', '--film', 'film.json')
  reject('audio_duration', 'qc', 'short.mp4', '--film', 'film.json')
  const good = run('export', 'film.json', '--strict', '-o', 'complete.mp4')
  assert.equal(good.qc.width, 256)
  assert.equal(good.qc.sound.has_audio, true)
})
