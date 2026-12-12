import assert from 'node:assert/strict'
import { test } from 'node:test'
import { project } from './cli.mjs'

test('a late excerpt matches the full film across a held frame, a loop and a source trim', (t) => {
  const layer = { type: 'layer', src: 'clip.mkv' }
  const { stage, ffmpeg, rgb } = project(t, {
    width: 64,
    height: 64,
    duration_sec: 2.5,
    overlay: [
      { ...layer, rect: [0, 0, 32, 64], from: 0.1475 },
      { ...layer, rect: [32, 0, 32, 32], from: 0.25, loop: true },
      { ...layer, rect: [32, 32, 32, 32], start_sec: 0.15 },
    ],
  })
  ffmpeg('-f', 'lavfi', '-i', 'testsrc2=s=64x64:r=15:d=1', '-pix_fmt', 'bgra', '-c:v', 'ffv1', layer.src)
  const lossless = ['--preset', 'ultrafast', '--crf', '0']
  stage(...lossless, '-o', 'film.mp4')
  const film = rgb('film.mp4')
  const bytes = 64 * 64 * 3
  for (const [from, to] of [
    [19, 37],
    [50, 55],
  ]) {
    const path = `part-${from}.mp4`
    stage(...lossless, '--from', String(from), '--to', String(to), '-o', path)
    assert.deepEqual(rgb(path), film.subarray(from * bytes, to * bytes))
  }
})
