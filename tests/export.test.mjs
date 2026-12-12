import assert from 'node:assert/strict'
import { test } from 'node:test'
import { join } from 'node:path'
import { readFileSync, writeFileSync } from 'node:fs'
import { project } from './cli.mjs'

test('review, still and excerpt agree on the absolute frame of media and native overlays', (t) => {
  const { stage, ffmpeg, rgb, count } = project(t, {
    surfaces: [{ name: 'card', position: [0, 0, 0], size: [3, 3], textures: [{ src: 'card%d.png' }] }],
    overlay: [{ type: 'rect', color: '#000000', rect: [0, 0, 32, 32], opacity: [0, 1, 0] }],
  })
  for (const [index, color] of ['red', 'lime', 'blue'].entries()) {
    ffmpeg('-f', 'lavfi', '-i', `color=c=${color}:s=128x128`, '-frames:v', '1', `card${index}.png`)
  }
  stage('--at', '0.04,2', '--from', '1', '--to', '3', '-o', 'part.mp4')
  stage('--frame', '1', '-o', 'still.png')
  assert.equal(count('part.mp4'), 2)
  assert.deepEqual(rgb('review/t0.04.png'), rgb('still.png'))
  for (const path of ['still.png', 'part.mp4']) {
    const data = rgb(path)
    assert.ok(data[1] < 8, 'frame one has a black marker')
    assert.ok(data[3 * (128 * 64 + 64) + 1] > 245, 'frame one has a green card')
  }
  assert.ok(rgb('review/t2.png')[2] > 245)
})

test('short and long soundtracks leave the picture intact, including a range after the sound ends', (t) => {
  const { stage, ffmpeg, count } = project(t)
  for (const duration of [0.25, 3]) {
    const sound = `tone-${duration}.wav`
    ffmpeg('-f', 'lavfi', '-i', `sine=duration=${duration}`, sound)
    stage('--audio', sound, '-o', 'film.mp4')
    assert.equal(count('film.mp4'), 48)
    stage('--audio', sound, '--from', '24', '-o', 'part.mp4')
    assert.equal(count('part.mp4'), 24)
  }
})

test('a shot list renders the same absolute frame as raw pixels, a PNG or an excerpt', (t) => {
  const { studio, raw, ffmpeg, rgb, count, write } = project(t)
  ffmpeg('-f', 'lavfi', '-i', 'color=c=red:s=256x256', '-frames:v', '1', 'page.png')
  const spec = JSON.parse(readFileSync(new URL('../examples/understudy.json', import.meta.url)))
  write('shots.json', { ...spec, width: 128, height: 128, page_image: 'page.png' })
  const args = ['render', 'shots.json']
  studio(...args, '--frame', '105', '-o', 'still.png')
  studio(...args, '--from', '105', '--to', '108', '-o', 'part.mp4')
  assert.equal(count('part.mp4'), 3)
  assert.deepEqual(rgb('still.png'), raw(...args, '--from', '105', '--to', '106', '--raw'))
})

test('invalid frame selections fail before writing the film', (t) => {
  const { stage } = project(t)
  assert.throws(() => stage('--from', '5', '--to', '5', '-o', 'out.mp4'), /invalid range/)
  assert.throws(() => stage('--frame', '48', '-o', 'out.png'), /outside/)
  assert.throws(() => stage('--frame', '1', '--to', '2', '-o', 'out.png'), /cannot be used/)
})

test('review holds repeated and final video frames at the stage frame rate', (t) => {
  const { stage, ffmpeg, rgb } = project(t, {
    surfaces: [{ name: 'clip', size: [3, 3], position: [0, 0, 0], textures: [{ src: 'video.mp4' }] }],
  })
  for (const [index, color] of ['red', 'lime', 'blue'].entries()) {
    ffmpeg('-f', 'lavfi', '-i', 'color=s=128x128:c=' + color, '-frames:v', '1', index + '.png')
  }
  ffmpeg('-framerate', '12', '-i', '%d.png', '-c:v', 'libx264', 'video.mp4')
  stage('--at', '0.042,0.125,1', '-o', 'film.mp4')
  const film = ffmpeg(
    '-i',
    'film.mp4',
    '-vf',
    'scale=1:1:flags=area,format=rgb24',
    '-f',
    'rawvideo',
    '-',
  )
  for (const [time, index, channel] of [
    [0.042, 1, 0],
    [0.125, 3, 1],
    [1, 24, 2],
  ]) {
    assert.ok(rgb(`review/t${time}.png`)[channel] > 240)
    assert.ok(film[index * 3 + channel] > 240)
  }
})

test('pipe reports QC before success and does not let a short bed end a sequence', (t) => {
  const { studio, ffmpeg, count } = project(t)
  ffmpeg('-f', 'lavfi', '-i', 'color=c=gray:s=128x128:r=24:d=1', 'frame%d.png')
  ffmpeg('-f', 'lavfi', '-i', 'sine=duration=0.25', 'bed.wav')
  const events = studio(
    'pipe',
    '--input',
    'frame%d.png',
    '--audio',
    'bed.wav',
    '--json',
    '--qc',
    '-o',
    'part.mp4',
  )
    .trim()
    .split('\n')
    .map(JSON.parse)
  assert.equal(events.at(-2).event, 'qc')
  assert.equal(events.at(-2).report.passed, true)
  assert.equal(events.at(-1).event, 'done')
  assert.equal(count('part.mp4'), 24)
})

test('a range starts at the same sparse motion override as an exact still', (t) => {
  const { stage, rgb, cwd } = project(t, {
    surfaces: [{ name: 'card', position: [0, 0, 0], size: [3, 3], color: '#000000' }],
  })
  const motion = [0, 12, 24].map((frame) =>
    JSON.stringify({ frame, surfaces: { card: { opacity: frame === 24 ? 0 : 1 } } }),
  )
  writeFileSync(join(cwd, 'motion.ndjson'), motion.join('\n'))
  stage('--motion', 'motion.ndjson', '--from', '24', '--to', '26', '-o', 'part.mp4')
  stage('--motion', 'motion.ndjson', '--frame', '24', '-o', 'still.png')
  const film = rgb('part.mp4')
  assert.ok(film[0] > 240 && rgb('still.png')[0] > 240)
  assert.ok(film[128 * 128 * 3] < 8)
})
