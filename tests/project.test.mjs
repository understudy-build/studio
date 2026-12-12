import { test } from 'node:test'
import assert from 'node:assert/strict'
import { project } from './cli.mjs'

test('a generated project renders without external assets and keeps edits on reinitialization', (t) => {
  const { studio, write, scene, count } = project(t)
  studio('init', 'demo')
  const path = 'demo/stage.json'
  const info = JSON.parse(studio('inspect', path, '--json'))
  assert.equal(info.frames, 120)
  assert.deepEqual(info.warnings, [])
  assert.deepEqual(info.assets, ['demo/inbox.svg'])
  const events = studio('stage', path, '--json', '--from', '60', '--to', '63', '-o', 'part.mp4')
    .trim()
    .split('\n')
    .map(JSON.parse)
  assert.equal(events[0].frame, 60)
  assert.equal(events.at(-2).done, 3)
  assert.equal(events.at(-1).event, 'done')
  assert.equal(events.at(-1).frames, 3)
  assert.equal(count('part.mp4'), 3)
  write(path, { ...scene, fonts: ['missing.ttf'] })
  studio('init', 'demo')
  const updated = JSON.parse(studio('inspect', path, '--json'))
  assert.equal(updated.frames, 48)
  assert.match(updated.warnings.join(' '), /missing.ttf/)
})

test('inspection rejects ambiguous documents and broken tracks', (t) => {
  const { studio, write, scene } = project(t)
  write('both.json', { ...scene, shots: [] })
  assert.throws(() => studio('inspect', 'both.json', '--json'), /either a shot list or a stage/)
  write('bad.json', {
    ...scene,
    camera: {
      ...scene.camera,
      distance: [
        [1, 2],
        [0, 1],
      ],
    },
  })
  assert.throws(() => studio('inspect', 'bad.json', '--json'), /camera.distance/)
})
