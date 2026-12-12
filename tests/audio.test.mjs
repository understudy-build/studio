import { test } from 'node:test'
import assert from 'node:assert/strict'
import { project } from './cli.mjs'

test('sound cues follow edits, loop, fade, and mix with the soundtrack in an excerpt', (t) => {
  const { stage, ffmpeg, count } = project(t, {
    audio: [
      { src: 'click.wav', at: 1.25, loop: true, duration_sec: 0.5, fade_in_sec: 0.1, fade_out_sec: 0.1 },
      { src: 'click.wav', at: 1, volume: 0 },
    ],
  })
  ffmpeg('-f', 'lavfi', '-i', 'sine=frequency=600:duration=0.1', 'click.wav')
  ffmpeg('-f', 'lavfi', '-i', 'anullsrc=r=44100:d=0.12', 'bed.wav')
  stage('--from', '24', '--audio', 'bed.wav', '-o', 'part.mp4')
  assert.equal(count('part.mp4'), 24)
  const pcm = ffmpeg('-i', 'part.mp4', '-ac', '1', '-ar', '8000', '-f', 's16le', '-')
  function peak(ms) {
    let max = 0
    for (let i = ms * 16; i < (ms + 20) * 16; i += 2) max = Math.max(max, Math.abs(pcm.readInt16LE(i)))
    return max
  }
  assert.ok(peak(80) < 50)
  assert.ok(peak(480) > 1000)
  assert.ok(peak(260) < peak(480) * 0.6)
  assert.ok(peak(720) < peak(480) * 0.6)
  assert.ok(peak(850) < 50)
})

test('invalid fades and absent audio sources name the offending cue or path', (t) => {
  const { stage, write, scene } = project(t, {
    audio: [{ src: 'no.wav', duration_sec: 1, fade_out_sec: 1.5 }],
  })
  assert.throws(() => stage('-o', 'film.mp4'), /audio 0/)
  write('stage.json', { ...scene, audio: [{ src: 'no.wav' }] })
  assert.throws(() => stage('-o', 'film.mp4'), /missing audio file .*no.wav/)
})
