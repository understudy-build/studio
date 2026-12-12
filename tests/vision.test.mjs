import assert from 'node:assert/strict'
import { test } from 'node:test'
import { join } from 'node:path'
import { readFileSync, writeFileSync } from 'node:fs'
import { project } from './cli.mjs'

const card = { name: 'story', color: '#110000', size: [1, 1], position: [0, 0, 0] }
const cursor = { type: 'cursor', x: 64, y: 64, clicks: [{ at: 1, target: 'story' }] }
const report = (studio, options = []) =>
  JSON.parse(studio('review', 'stage.json', '--json', '--report-only', ...options))

test('moving an interaction after the cursor and subject exit fails review before export', (t) => {
  const hide = Array.from({ length: 25 }, (_, i) => (i === 24 ? 0 : 1))
  const { studio, scene, write, cwd } = project(t, {
    surfaces: [{ ...card, opacity: hide }],
    overlay: [{ ...cursor, opacity: hide }],
  })
  const broken = report(studio, ['--limit', '1'])
  assert.deepEqual(broken.frames, [24])
  assert.equal(broken.passed, false)
  assert.deepEqual(
    broken.diagnostics.map(({ code, last_visible_frame, frame }) => [code, last_visible_frame, frame]),
    [
      ['click_cursor_invisible', 23, 24],
      ['click_target_invisible', 23, 24],
    ],
  )
  assert.equal(broken.diagnostics[1].path, '/overlay/0/clicks/0')
  assert.equal(broken.diagnostics[1].subject, 'story')
  assert.throws(
    () => studio('review', 'stage.json', '--strict', '--json', '--report-only'),
    (err) => {
      assert.equal(JSON.parse(err.stdout).diagnostics.length, 2)
      return true
    },
  )
  assert.deepEqual(
    JSON.parse(studio('explain', 'stage.json', '--frame', '24', '--json')).diagnostics,
    broken.diagnostics,
  )
  write('stage.json', { ...scene, surfaces: [card], overlay: [cursor] })
  const fixed = report(studio, ['--strict'])
  assert.equal(fixed.passed, true)
  assert.ok([0, 23, 24, 25, 47].every((n) => fixed.frames.includes(n)))
  assert.equal(fixed.output, null)
  writeFileSync(
    join(cwd, 'motion.ndjson'),
    JSON.stringify({ frame: 24, surfaces: { story: { opacity: 0 } } }),
  )
  const changed = report(studio, ['--motion', 'motion.ndjson'])
  assert.equal(changed.diagnostics[0].code, 'click_target_invisible')
})

test('hit tests use projected geometry, rounded corners and depth rather than axis-aligned bounds', (t) => {
  const { studio, scene, write } = project(t, { surfaces: [card], overlay: [cursor] })
  const check = (surfaces, { x = 64, y = 64 } = {}) => {
    write('stage.json', { ...scene, surfaces, overlay: [{ ...cursor, x, y }] })
    return report(studio).diagnostics.map((d) => d.code)
  }
  assert.deepEqual(check([card], { x: 88, y: 88 }), [])
  assert.deepEqual(check([{ ...card, corner_radius: 0.5 }], { x: 88, y: 88 }), ['click_target_missed'])
  assert.deepEqual(check([{ ...card, rotation_deg: [0, 0, 45] }], { x: 89, y: 89 }), [
    'click_target_missed',
  ])
  assert.deepEqual(check([card], { x: 128 }), ['click_offscreen'])
  assert.deepEqual(check([{ ...card, position: [0, 0, 7] }]), ['click_target_invisible'])
  assert.deepEqual(check([]), ['click_target_missing'])
  assert.deepEqual(check([card, card]), ['click_target_ambiguous'])
  const front = { ...card, name: 'cover', position: [0, 0, 1] }
  assert.deepEqual(check([front, card]), ['click_target_occluded'])
  assert.deepEqual(check([card, { ...front, opacity: 0.5 }]), [])
  assert.deepEqual(check([card, front]), ['click_target_occluded'])
  const details = JSON.parse(studio('explain', 'stage.json', '--frame', '24', '--json'))
  assert.equal(details.surfaces[0].center_occluded_by, 'cover')
  assert.ok(details.surfaces[0].bounds[0] > 35 && details.surfaces[0].bounds[0] < 37)
  assert.equal(details.surfaces[0].depth, 4)
  assert.deepEqual(details.overlay[0].hotspot, [64, 64])
  assert.equal(details.overlay[0].click, true)
})

test('explain follows the real texture schedule, sound length, volume and cut', (t) => {
  const { studio, ffmpeg } = project(t, {
    cuts: [24],
    audio: [{ src: 'click.wav', at: 1, volume: 0.5, fade_in_sec: 0.2 }],
    surfaces: [
      {
        name: 'clip',
        size: [2, 2],
        position: [0, 0, 0],
        textures: [{ src: 'one.png' }, { from: 1, src: 'two.png', wipe: { duration_sec: 0.5 } }],
      },
    ],
  })
  for (const name of ['one', 'two'])
    ffmpeg('-f', 'lavfi', '-i', 'color=c=red:s=128x128', '-frames:v', '1', name + '.png')
  ffmpeg('-f', 'lavfi', '-i', 'sine=duration=0.3', 'click.wav')
  const frame = (index) =>
    JSON.parse(studio('explain', 'stage.json', '--frame', String(index), '--json'))
  assert.equal(frame(24).cut, true)
  const middle = frame(30)
  assert.equal(middle.surfaces[0].texture.src, 'two.png')
  assert.equal(middle.surfaces[0].wipe.previous, 'one.png')
  assert.equal(middle.surfaces[0].wipe.boundary, 0.5)
  assert.equal(middle.audio[0].gain, 0.5)
  assert.deepEqual(frame(32).audio, [])
  const plan = report(studio)
  assert.ok(plan.samples.find((s) => s.frame === 30).labels.includes('Wipe midpoint'))
  assert.ok(plan.samples.find((s) => s.frame === 24).labels.includes('Cut'))
})

test('bounded contact sheet includes frame captions, handles one-frame scenes and protects inputs', (t) => {
  const { studio, rgb, cwd, write, scene } = project(t, { duration_sec: 1 / 24, background: '#ff0000' })
  const result = JSON.parse(studio('review', 'stage.json', '--json', '-o', 'review/evidence001.png'))
  assert.deepEqual(result.frames, [0])
  assert.equal(result.output, 'review/evidence001.png')
  const pixels = rgb(result.output)
  assert.ok(pixels[3 * (240 * 480 + 240)] > 245)
  const strip = pixels.subarray(480 * 480 * 3)
  assert.ok(strip.length > 0 && strip.some((v) => v > 180), 'label strip contains legible text')
  const before = readFileSync(join(cwd, result.output))
  for (const src of [result.output, 'review/evidence%03d.png']) {
    write('stage.json', {
      ...scene,
      surfaces: [{ name: 'photo', position: [0, 0, 0], size: [1, 1], textures: [{ src }] }],
    })
    assert.throws(() => studio('review', 'stage.json', '-o', result.output), /cannot replace an input/)
    assert.deepEqual(readFileSync(join(cwd, result.output)), before)
  }
})

test('projection and review reject invalid inputs before allocating a sheet', (t) => {
  const { studio, write, scene } = project(t)
  for (const cuts of [[0], [1, 1], [4, 2], [48]]) {
    write('stage.json', { ...scene, cuts })
    assert.throws(() => report(studio), /cuts\[/)
  }
  write('stage.json', scene)
  assert.throws(() => studio('explain', 'stage.json', '--frame', '48'), /outside/)
  assert.throws(() => studio('review', 'stage.json', '--limit', '65'), /65/)
  write('stage.json', { ...scene, width: 4294967295 })
  assert.throws(() => report(studio), /8192/)
})

test('review reports missing audio and ink outside the frame after a fractional rise', (t) => {
  const { studio } = project(t, {
    audio: [{ src: 'missing.wav', at: 1 }],
    overlay: [
      {
        type: 'text',
        text: 'Cut',
        center: [64, 3],
        font: { family: 'sans-serif', size: 24, color: '#000000' },
        rise: { at: 0.01, duration: 0.01 },
      },
    ],
  })
  const broken = report(studio)
  assert.deepEqual(
    broken.diagnostics.map(({ code, frame }) => [code, frame]),
    [
      ['text_clipped', 1],
      ['audio_missing', 24],
    ],
  )
  assert.equal(broken.diagnostics[0].subject, 'Cut')
})

test('a cluster of interactions leaves room for movement and both ends of a shot', (t) => {
  const move = Array.from({ length: 48 }, (_, i) => (i >= 32 ? 1 : 0))
  const { studio } = project(t, {
    surfaces: [{ ...card, position: [move, 0, 0] }],
    overlay: [{ ...cursor, clicks: [{ at: 0.4 }, { at: 0.5 }] }],
  })
  const plan = report(studio, ['--limit', '5'])
  assert.deepEqual(plan.frames, [0, 10, 12, 32, 47])
  assert.ok(plan.samples[3].labels.includes('Surface change'))
  assert.throws(() => studio('explain', 'stage.json', '--mark', 'send'), /requires an authored film/)
  assert.throws(() => studio('review', 'stage.json', '--retime', 'send=1'), /require an authored film/)
})
