import { test } from 'node:test'
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { defineFilm, linear, spring, stagger } from '../author/studio.ts'
import { project } from './cli.mjs'

test('sampled tracks delay, loop, overshoot, and settle at exact frame boundaries', () => {
  const film = defineFilm({ duration: 2, fps: 10 })
  const at = stagger(2, { gap: 0.1 })
  const track = film.track([0, 8], { at, duration: 0.4, ease: linear, loop: true })
  assert.deepEqual(track.slice(0, 8), [0, 0, 0, 2, 4, 6, 0, 2])
  const entrance = film.track([0, 1], { at, duration: 1, ease: spring({ bounce: 0.2 }) })
  assert.ok(Math.max(...entrance) > 1.1)
  assert.equal(entrance[12], 1)
  assert.throws(() => film.sample(() => Infinity), /frame 0/)
})

test('cursor ripples and sounds share a timestamp in the stage consumed by Studio', (t) => {
  const { studio, write, ffmpeg } = project(t)
  const film = defineFilm({ width: 128, height: 128, duration: 1 })
  film.cursor([32, 54], [{ at: 0.5, sound: 'click.wav' }])
  ffmpeg('-f', 'lavfi', '-i', 'sine=duration=0.1', 'click.wav')
  write('demo.json', film)
  const info = JSON.parse(studio('inspect', 'demo.json', '--json'))
  assert.equal(info.audio[0].at, 0.5)
  assert.deepEqual(info.warnings, [])
  const states = JSON.parse(JSON.stringify(film))
  assert.equal(info.audio[0].at, states.overlay[0].clicks[0].at)
})

test('both generated scripts render independently of the source tree', (t) => {
  const { cwd, studio, write, count } = project(t)
  studio('init')
  for (const name of ['showcase', 'gallery']) {
    const json = execFileSync(process.execPath, [name + '.ts'], { cwd })
    write('film.json', JSON.parse(json))
    studio('stage', 'film.json', '--from', '30', '--to', '33', '--scale', '0.25', '-o', 'part.mp4')
    assert.equal(count('part.mp4'), 3)
  }
})
