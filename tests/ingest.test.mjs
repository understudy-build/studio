import assert from 'node:assert/strict'
import { existsSync, mkdirSync, readFileSync, renameSync, rmSync, symlinkSync } from 'node:fs'
import { join } from 'node:path'
import { test } from 'node:test'
import { project } from './cli.mjs'

function delivery(t) {
  const { studio, ffmpeg, cwd, write, rgb, count } = project(t)
  const run = (command, ...args) =>
    JSON.parse(
      studio(command, ...args, '--json')
        .trim()
        .split('\n')
        .at(-1),
    )
  const ingest = (file, out = 'film') => run('ingest', file, '--out', out)
  const image = (file, color = 'red') =>
    ffmpeg('-f', 'lavfi', '-i', 'color=c=' + color + ':s=128x128', '-frames:v', '1', file)
  const pixel = (file, { x = 64, y = 64 } = {}) => {
    const i = 3 * (y * 128 + x)
    return Array.from(rgb(file).subarray(i, i + 3))
  }
  return { run, ingest, image, pixel, cwd, write, ffmpeg, count }
}

test('retina DOM boxes frame the selected control without baking a crop into the asset', (t) => {
  const { run, ingest, ffmpeg, cwd, write, pixel } = delivery(t)
  ffmpeg(
    '-f',
    'lavfi',
    '-i',
    'color=c=red:s=256x256,drawbox=x=192:y=0:w=64:h=64:color=blue:t=fill',
    '-frames:v',
    '1',
    'browser.png',
  )
  write('capture.json', {
    version: 1,
    width: 128,
    height: 128,
    clips: [
      { name: 'overview', src: 'browser.png', duration_sec: 0.5 },
      {
        name: 'send',
        src: 'browser.png',
        viewport: { width: 128, height: 128 },
        regions: { button: { x: 96, y: 0, width: 32, height: 32 } },
        focus: 'button',
      },
    ],
  })
  const result = ingest('capture.json')
  assert.equal(result.assets.length, 1)
  assert.deepEqual(
    result.scenes.map((s) => [s.name, s.frames]),
    [
      ['overview', 12],
      ['send', 72],
    ],
  )
  assert.deepEqual(JSON.parse(readFileSync(result.film, 'utf8')).scenes[1].capture.regions.button, {
    x: 192,
    y: 0,
    width: 64,
    height: 64,
  })
  rmSync(join(cwd, 'browser.png'))
  renameSync(join(cwd, 'film'), join(cwd, 'moved'))
  const film = 'moved/film.json'
  const details = run('explain', film, '--scene', 'send', '--frame', '0')
  assert.equal(details.absolute_frame, 12)
  assert.equal(details.surfaces[0].name, 'send')
  assert.ok(Math.abs(details.surfaces[0].bounds[0] + 384) < 0.01)
  run('export', film, '--frame', '0', '--out', 'overview.png')
  run('export', film, '--frame', '12', '--out', 'button.png')
  assert.ok(pixel('overview.png')[0] > 210)
  assert.ok(pixel('button.png', { x: 25, y: 90 })[2] > 210)
})

test('generator clips keep the probed frame rate, the audio stream and synchronized trims', (t) => {
  const { run, ingest, ffmpeg, write, count } = delivery(t)
  ffmpeg(
    '-f',
    'lavfi',
    '-i',
    'color=c=red:s=130x128:d=0.5:r=30',
    '-f',
    'lavfi',
    '-i',
    'sine=duration=0.5',
    '-c:v',
    'libx264',
    '-c:a',
    'aac',
    'take.mp4',
  )
  const original = ingest('take.mp4')
  assert.equal(original.width, 136)
  assert.equal(original.fps, 30)
  assert.equal(original.scenes[0].frames, 15)
  assert.equal(original.scenes[0].audio, true)
  write('clips.json', {
    version: 1,
    clips: [
      { name: 'trim', src: 'take.mp4', start_sec: 0.2 },
      { name: 'hold', src: 'take.mp4', muted: true, duration_sec: 0.2 },
    ],
  })
  const result = ingest('clips.json', 'edited')
  const details = run('explain', result.film, '--frame', '0')
  assert.ok(Math.abs(details.surfaces[0].texture.start_sec - 0.2) < 1e-6)
  assert.equal(details.audio[0].start_sec, 0.2)
  assert.deepEqual(run('explain', result.film, '--frame', '9').audio, [])
  const rendered = run('export', result.film, '--encoder', 'x264', '--out', 'cut.mp4')
  assert.equal(rendered.audio, true)
  assert.equal(count('cut.mp4'), 15)
  assert.ok(run('sound', 'cut.mp4').has_audio)
})

test('a numbered frame sequence survives removing the source folder and uses natural order', (t) => {
  const { ingest, cwd, image, run, pixel } = delivery(t)
  mkdirSync(join(cwd, 'frames'))
  image('frames/f10.png', 'blue')
  image('frames/f2.png')
  const result = ingest('frames')
  assert.equal(result.scenes[0].frames, 2)
  assert.equal(result.scenes[0].kind, 'sequence')
  rmSync(join(cwd, 'frames'), { recursive: true })
  run('export', result.film, '--frame', '0', '--out', 'first.png')
  run('export', result.film, '--frame', '1', '--out', 'last.png')
  assert.ok(pixel('first.png')[0] > 210)
  assert.ok(pixel('last.png')[2] > 210)
})

test('ingest preserves existing folders and rejects bad regions and escaped files atomically', (t) => {
  const { ingest, cwd, image, write } = delivery(t)
  image('cover.png')
  const created = ingest('cover.png')
  const original = readFileSync(created.film)
  assert.throws(() => ingest('cover.png'), /output_exists/)
  assert.deepEqual(readFileSync(created.film), original)
  mkdirSync(join(cwd, 'captures'))
  image('captures/view.png')
  symlinkSync(join(cwd, 'cover.png'), join(cwd, 'captures', 'escaped.png'))
  for (const [clip, code] of [
    [{ src: 'view.png', focus: 'missing' }, 'invalid_capture'],
    [{ src: 'view.png', regions: { b: { x: -1, y: 0, width: 40, height: 50 } } }, 'invalid_capture'],
    [{ src: 'escaped.png' }, 'outside_root'],
    [{ src: '../cover.png' }, 'outside_root'],
  ]) {
    write('captures/bad.json', { version: 1, clips: [{ name: 'first', src: 'view.png' }, clip] })
    assert.throws(() => ingest('captures/bad.json', 'bad'), new RegExp(code))
    assert.ok(!existsSync(join(cwd, 'bad')))
  }
})
