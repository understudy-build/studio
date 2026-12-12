import { test } from 'node:test'
import assert from 'node:assert/strict'
import { writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { project } from './cli.mjs'
import { direct } from '../author/director.ts'

function report(studio, ...args) {
  return JSON.parse(
    studio(...args, '--json')
      .trim()
      .split('\n')
      .at(-1),
  )
}

test('retiming the generated film holds the click, framing, sound and dependent receipt together', (t) => {
  const { studio, cwd } = project(t)
  studio('init')
  writeFileSync(
    join(cwd, 'later.ts'),
    "import original from './technical.ts'\nexport default original.retime('send',{press:3.5})",
  )
  const before = report(studio, 'explain', 'technical.ts', '--frame', '90')
  const after = report(studio, 'explain', 'later.ts', '--frame', '105')
  assert.deepEqual(after.diagnostics, [])
  assert.deepEqual(before.camera, after.camera)
  assert.deepEqual(before.overlay[0].hotspot, after.overlay[0].hotspot)
  assert.ok(after.overlay[0].visible && after.overlay[0].click && after.surfaces[0].visible)
  assert.equal(after.audio[0].at, 3.5)
  const late = report(studio, 'inspect', 'later.ts')
  const initial = report(studio, 'inspect', 'technical.ts')
  assert.equal(late.frames - initial.frames, 15)
  assert.equal(late.scenes[0].marks.receipt - initial.scenes[0].marks.receipt, 15)
  const output = report(
    studio,
    'export',
    'technical.ts',
    '--mark',
    'press',
    '--retime',
    'send.press=3.5',
    '--aspect',
    'portrait',
    '-o',
    'pressed.png',
  )
  assert.equal(output.frame, 105)
})

test('camera fit follows tilted moving targets and preserves margins through changes of aspect and lens', (t) => {
  const { studio, write } = project(t)
  const film = direct({ width: 320, height: 192, fps: 24, style: 'precision' })
  film.scene('trace', ({ card, camera, click }) => {
    const target = card('card', { size: [3, 2], rotation: [24, 38, 19], color: '#ef1600' })
    target.move([1.5, -1, 1], { duration: 2 })
    camera.orbit(target, { from: -18, to: 25, roll: 12, elevation: 9, padding: 0.12, duration: 2 })
    click(target.region([0.68, 0.17, 0.22, 0.11]), { at: 0.75 })
  })
  for (const image of [
    film,
    film.reframe({ width: 192, height: 320 }),
    film.vary('wide'),
    film.vary('orbit'),
  ]) {
    const { stage } = image.toJSON().scenes[0]
    write('stage.json', stage)
    const state = report(studio, 'explain', 'stage.json', '--frame', '18')
    const [l, top, r, b] = state.surfaces[0].bounds
    assert.deepEqual(state.diagnostics, [])
    assert.ok(l >= stage.width * 0.119 && r <= stage.width * 0.881)
    assert.ok(top >= stage.height * 0.119 && b <= stage.height * 0.881)
  }
})

test('rack focus shifts from the nearest subject to the far plane without moving the lens', (t) => {
  const { studio, write } = project(t)
  const film = direct({ width: 320, height: 192, fps: 24 })
  film.scene('depth', ({ card, camera, hold }) => {
    const front = card('near', { position: [-0.5, 0, 0.4], size: [1, 1], color: '#00ff00' })
    const back = card('far', { position: [0.5, 0, -0.8], size: [1, 1], color: '#ff0000' })
    camera.frame(front)
    camera.rackFocus(back, { duration: 0.6 })
    hold(1)
  })
  write('stage.json', film.toJSON().scenes[0].stage)
  const state = (i) => report(studio, 'explain', 'stage.json', '--frame', String(i))
  const start = state(0),
    end = state(22)
  assert.ok(Math.abs(start.camera.distance - start.surfaces[0].depth) < 1e-4)
  assert.ok(Math.abs(end.camera.distance - end.surfaces[1].depth) < 1e-4)
  assert.ok(start.camera.position.every((x, i) => Math.abs(end.camera.position[i] - x) < 1e-4))
})

test('a responsive pair keeps its projected framing over a match cut', (t) => {
  const { studio, write } = project(t)
  const film = direct({ width: 320, height: 192, fps: 24, camera: 'wide' })
  for (const [index, name] of ['before', 'after'].entries()) {
    film.scene(name, ({ align, camera, card, hold }) => {
      const factor = index + 1
      const pair = align(
        ['#b00d08', '#edda97'].map((color, n) => card(String(n), { color, size: [factor, factor] })),
        {
          center: [index, 0, 0],
          gap: 0.2 * factor,
        },
      )
      if (index === 0) camera.frame(pair, { padding: 0.075, azimuth: -10 })
      else camera.matchCut(pair)
      hold(0.5)
    })
  }
  for (const [index, cut] of [film, film.reframe({ width: 192, height: 320 })].entries()) {
    write('film.json', cut)
    const bounds = (frame) =>
      report(studio, 'explain', 'film.json', '--frame', String(frame)).surfaces.map((s) => s.bounds)
    const first = bounds(11)
    const next = bounds(12)
    assert.ok(first[0][2 + index] < first[1][index])
    assert.ok(first.flat().every((value, i) => Math.abs(next.flat()[i] - value) < 0.001))
  }
})

test('a follow can lock at a mark before the subject choreography is written', (t) => {
  const { studio, write } = project(t)
  const film = direct({ width: 320, height: 192, fps: 24 })
  film.scene('stop', ({ camera, card, mark }) => {
    const subject = card('moving', { color: '#123456', size: [1, 1] })
    camera.follow(subject)
    camera.frame(subject, { after: mark('lock', { at: 0.5 }) })
    subject.move([1.5, 0, 0], { duration: 1 })
  })
  write('film.json', film)
  const position = (i) => report(studio, 'explain', 'film.json', '--frame', String(i)).camera.position
  assert.ok(position(6)[0] > 0)
  assert.equal(position(12)[0], 0.75)
  assert.deepEqual(position(12), position(22))
})

test('clip timing trims and retimes the source and its sound, subtitles switch on the exact frame', (t) => {
  const { studio, ffmpeg, count, write } = project(t)
  ffmpeg(
    '-f',
    'lavfi',
    '-i',
    'color=blue:s=128x128:r=24:d=2',
    '-f',
    'lavfi',
    '-i',
    'sine=frequency=300:duration=2',
    '-c:v',
    'libx264',
    '-c:a',
    'aac',
    'source.mp4',
  )
  const film = direct({ style: 'documentary', width: 128, height: 128, fps: 24 })
  film.scene('tape', ({ clip, camera, captions }) => {
    const shot = clip('test', {
      src: 'source.mp4',
      size: [2, 2],
      in: 0.5,
      out: 1.5,
      speed: 2,
      sound: { bus: 'voice' },
    })
    camera.frame(shot)
    captions(
      [
        { text: 'First', start: 0.018, end: 0.24 },
        { text: 'Next', start: 0.24, end: 0.5 },
      ],
      { size: 12 },
    )
  })
  write('project.json', film)
  const result = report(studio, 'export', 'project.json', '-o', 'edit.mp4')
  assert.equal(count('edit.mp4'), 12)
  assert.equal(result.audio, true)
  const step = (i) =>
    report(studio, 'explain', 'project.json', '--frame', String(i))
      .overlay.filter((o) => o.visible)
      .map((o) => o.text)
  assert.deepEqual(step(5), ['First'])
  assert.deepEqual(step(6), ['Next'])
  const pcm = ffmpeg('-i', 'edit.mp4', '-ac', '1', '-ar', '8000', '-f', 's16le', '-')
  assert.ok(pcm.some((n) => n > 20))
})

test('the drawn line advances across the generated kinetic scene', (t) => {
  const { studio, ffmpeg } = project(t)
  studio('init')
  function ink(frame) {
    report(
      studio,
      'export',
      'kinetic.ts',
      '--scene',
      'resolution',
      '--frame',
      String(frame),
      '-o',
      'still.png',
    )
    const bytes = ffmpeg(
      '-i',
      'still.png',
      '-vf',
      'scale=640:360',
      '-pix_fmt',
      'rgb24',
      '-f',
      'rawvideo',
      '-',
    )
    let count = 0
    for (let i = 640 * 130 * 3; i < 640 * 230 * 3; i += 3)
      if (bytes[i] > 170 && bytes[i + 1] < 145) count++
    return count
  }
  const short = ink(6)
  assert.ok(short > 100 && ink(32) > 2 * short)
})

test('bad edits report the affected scene and stop before generating invalid geometry or huge tracks', () => {
  function fail(setup, regex, options = {}) {
    const film = direct(options)
    film.scene('lead', setup)
    assert.throws(() => film.toJSON(), regex)
  }
  fail(({ hold }) => hold(Number.POSITIVE_INFINITY), /lead.*finite/)
  fail(({ hold }) => hold(999999), /lead.*1000000/)
  fail(({ mark }) => {
    mark('cursor')
    mark('cursor')
  }, /lead.*duplicate mark/)
  fail(
    ({ camera, card }) => camera.frame(card('a', { color: '#ffffff' }), { padding: 0.51 }),
    /lead.*padding/,
  )
  fail(({ title }) => title('Long title here'), /lead.*shrink/, {
    minTextSize: 76,
    width: 128,
    height: 128,
  })
  fail(
    ({ camera, card }) =>
      camera.orbit(card('turntable', { color: '#ffffff' }), { from: -33, to: 45, duration: 1 }),
    /lead.*camera speed/,
    { maxCameraSpeed: 1 },
  )
  fail(({ card, click }) => click(card('hidden', { color: '#ffffff', opacity: 0 })), /lead.*hidden/)
  fail(
    ({ captions }) =>
      captions([
        { start: 0.7, end: 1, text: 'One' },
        { start: 0.4, end: 0.6, text: 'Two' },
      ]),
    /lead.*ordered/,
  )
})
