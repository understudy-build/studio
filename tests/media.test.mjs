import assert from 'node:assert/strict'
import { test } from 'node:test'
import { join } from 'node:path'
import { statSync, writeFileSync } from 'node:fs'
import { project } from './cli.mjs'
import * as media from '../author/media.mjs'

const options = (cwd) => ({ base: cwd, cache: join(cwd, "editor's cache") })

test('camera media trims the selected interval, retimes it, and composites a real luminance matte', async (t) => {
  const { cwd, ffmpeg, scene, stage, write, rgb } = project(t, {
    duration_sec: 1,
    background: '#000000',
  })
  ffmpeg(
    '-f',
    'lavfi',
    '-i',
    'color=blue:s=64x64:r=24:d=1',
    '-f',
    'lavfi',
    '-i',
    'color=red:s=64x64:r=24:d=1',
    '-filter_complex',
    'concat=n=2:v=1:a=0',
    '-c:v',
    'libx264',
    'original.mp4',
  )
  ffmpeg('-f', 'lavfi', '-i', 'color=lime:s=32x32', '-frames:v', '1', 'green.png')
  ffmpeg(
    '-f',
    'lavfi',
    '-i',
    'color=white:s=64x64,drawbox=x=32:y=0:w=32:h=64:color=black:t=fill',
    '-frames:v',
    '1',
    'mask.png',
  )
  const original = {
    src: 'original.mp4',
    start_sec: 0.5,
    edit: {
      out_sec: 1.5,
      speed: 2,
      mask: 'mask.png',
      blend: { src: 'green.png', mode: 'screen', opacity: 0.8 },
    },
  }
  const input = { ...scene, overlay: [{ type: 'layer', ...original }] }
  const prepared = await media.prepare(input, options(cwd))
  assert.equal(input.overlay[0].src, 'original.mp4')
  const [{ src }] = prepared.overlay
  assert.deepEqual(prepared.overlay, [{ type: 'layer', src }])
  const pixels = ffmpeg('-i', src, '-f', 'rawvideo', '-pix_fmt', 'rgba', '-')
  const sample = (frame, x = 10) => [
    ...pixels.subarray((frame * 64 * 64 + x) * 4, (frame * 64 * 64 + x + 1) * 4),
  ]
  assert.equal(pixels.length, 12 * 64 * 64 * 4)
  assert.ok(sample(0)[2] > 240 && sample(0)[1] > 180)
  assert.ok(sample(10)[0] > 240 && sample(10)[1] > 180)
  assert.ok(sample(0)[3] > 245 && sample(0, 52)[3] < 10)
  const written = statSync(src).mtimeMs
  assert.deepEqual(await media.prepare(input, options(cwd)), prepared)
  assert.equal(statSync(src).mtimeMs, written)
  writeFileSync(src, 'corrupt cache entry')
  assert.deepEqual(await media.prepare(input, options(cwd)), prepared)
  write('stage.json', prepared)
  stage('--frame', '10', '-o', 'still.png')
  const still = rgb('still.png')
  assert.ok(still[30 * 3] > 230 && still[95 * 3] < 15)
  ffmpeg('-y', '-f', 'lavfi', '-i', 'color=black:s=64x64', '-frames:v', '1', 'mask.png')
  const changed = await media.prepare(input, options(cwd))
  assert.notEqual(changed.overlay[0].src, src)
})

function editSuite(t, { fps = 24, frames = 24 } = {}) {
  const rig = project(t, { duration_sec: frames / fps, fps })
  const { scene, cwd, ffmpeg } = rig
  const part = "scene's number one.mp4"
  ffmpeg(
    '-f',
    'lavfi',
    '-i',
    `color=navy:s=128x128:r=${fps}`,
    '-frames:v',
    String(frames),
    '-c:v',
    'libx264',
    part,
  )
  const pcm = (file) => ffmpeg('-i', file, '-ac', '1', '-ar', '8000', '-f', 's16le', '-')
  function peak(pcm, ms) {
    let high = 0
    for (let i = ms * 16; i < (ms + 25) * 16; i += 2) high = Math.max(high, Math.abs(pcm.readInt16LE(i)))
    return high
  }
  async function exportFilm(tracks, { output = "render's film.mp4", audio, mix, offset = 0 } = {}) {
    const scenes = tracks.map((clips, i) => ({
      name: 'Cut ' + (i + 1),
      stage: { ...scene, audio: clips },
    }))
    return media.finish(
      { fps, scenes, audio, mix },
      { ...options(cwd), output, parts: tracks.map(() => part), offset },
    )
  }
  return { ...rig, pcm, peak, exportFilm }
}

test('the first cue ends at the scene boundary and the next cue starts in local time', async (t) => {
  const { ffmpeg, exportFilm, pcm, peak, count } = editSuite(t)
  ffmpeg('-f', 'lavfi', '-i', 'sine=frequency=600:duration=0.15', 'tone.wav')
  const result = await exportFilm([
    [{ src: 'tone.wav', loop: true, at: 0.25 }],
    [{ src: 'sfx:click', at: 0.4 }],
  ])
  assert.equal(result.frames, 48)
  assert.equal(count(result.output), 48)
  assert.equal(result.audio, true)
  const samples = pcm(result.output)
  assert.ok(peak(samples, 50) < 80)
  assert.ok(peak(samples, 800) > 1000)
  assert.ok(peak(samples, 1050) < 80)
  assert.ok(peak(samples, 1400) > 1200)
  assert.ok(peak(samples, 1500) < 80)
})

test('global audio trims in absolute time and clip speed preserves local fades and gain', async (t) => {
  const { ffmpeg, cwd, exportFilm, pcm, peak } = editSuite(t)
  ffmpeg('-f', 'lavfi', '-i', 'sine=frequency=600:duration=1', 'tone.wav')
  const audio = [
    {
      src: 'tone.wav',
      at: 1.75,
      speed: 2,
      volume: 0.55,
      duration_sec: 0.5,
      fade_out_sec: 0.12,
      bus: 'music',
    },
  ]
  const result = await exportFilm([[]], { audio, offset: 1.5 })
  const samples = pcm(result.output)
  assert.ok(peak(samples, 50) < 50)
  assert.ok(peak(samples, 330) > 950)
  assert.ok(peak(samples, 700) < peak(samples, 420) * 0.65)
  assert.ok(peak(samples, 820) < 50)
  const [native] = await media.nativeAudio(audio, options(cwd))
  assert.equal(native.speed, undefined)
  assert.equal(native.bus, undefined)
  assert.ok(Math.abs(pcm(native.src).length / 16000 - 0.5) < 0.04)
  const later = await exportFilm([[]], { audio, offset: 2 })
  assert.ok(peak(pcm(later.output), 40) > 900)
  assert.ok(peak(pcm(later.output), 360) < 40)
})

test('slowing a silent interval cannot pull sound across either edge of the source cut', async (t) => {
  const { ffmpeg, exportFilm, pcm } = editSuite(t)
  ffmpeg(
    '-f',
    'lavfi',
    '-i',
    'sine=frequency=600:duration=1:sample_rate=48000',
    '-af',
    'aeval=if(between(t\\,0.25\\,0.75)\\,0\\,val(0))',
    'dialogue.wav',
  )
  const { output } = await exportFilm([
    [{ src: 'dialogue.wav', start_sec: 0.25, speed: 0.5, duration_sec: 1 }],
  ])
  assert.ok(pcm(output).every((byte) => !byte))
  await assert.rejects(exportFilm([[{ src: 'dialogue.wav', start_sec: 2 }]]), /selected interval/)
})

test('a speaking voice ducks music and silence releases the compressor', async (t) => {
  const { ffmpeg, exportFilm, peak } = editSuite(t)
  ffmpeg('-f', 'lavfi', '-i', 'sine=frequency=200:duration=0.15', 'bed.wav')
  ffmpeg('-f', 'lavfi', '-i', 'sine=frequency=2400:duration=0.3', 'voice.wav')
  const result = await exportFilm([[{ src: 'voice.wav', at: 0.2, bus: 'voice' }]], {
    audio: [{ src: 'bed.wav', loop: true, bus: 'music' }],
    mix: { voice: 0.8, duck_db: 12 },
  })
  const bass = ffmpeg(
    '-i',
    result.output,
    '-af',
    'lowpass=f=320,lowpass=f=320',
    '-ac',
    '1',
    '-ar',
    '8000',
    '-f',
    's16le',
    '-',
  )
  assert.ok(peak(bass, 350) < peak(bass, 100) * 0.4)
  assert.ok(peak(bass, 910) > peak(bass, 100) * 0.85)
})

test('uneven frame durations concatenate to the expected silent track', async (t) => {
  const { exportFilm, count } = editSuite(t, { fps: 30, frames: 7 })
  const result = await exportFilm([[], [], []])
  assert.equal(result.duration_sec, 0.7)
  assert.equal(result.audio, false)
  assert.equal(count(result.output), 21)
})

test('measured loudness, peak, silence and RMS describe the encoded mix', async (t) => {
  const { ffmpeg, exportFilm } = editSuite(t, { frames: 96 })
  const silent = await exportFilm([[]])
  assert.equal((await media.soundReport(silent.output)).has_audio, false)
  ffmpeg('-f', 'lavfi', '-i', 'sine=frequency=440:duration=1', 'pad.wav')
  const film = await exportFilm(
    [[{ src: 'pad.wav', loop: true, at: 0.6, duration_sec: 2.9, bus: 'music' }]],
    { mix: { lufs: -16 } },
  )
  const report = await media.soundReport(film.output)
  assert.equal(report.duration_sec, 4)
  assert.equal(report.sample_rate, 48000)
  assert.equal(report.channels, 2)
  assert.ok(Math.abs(report.integrated_lufs + 16) < 1)
  assert.ok(report.true_peak_dbfs < 0 && report.true_peak_dbfs > -16)
  assert.ok(report.above90_db - report.sub90_db > 10)
  assert.equal(report.silence.length, 2)
  assert.ok(Math.abs(report.silence[0].end_sec - 0.6) < 0.02)
  assert.ok(Math.abs(report.silence[1].start_sec - 3.5) < 0.02)
})

test('beat analysis reports actual impulses and makes no tempo claim for silence', async (t) => {
  const { ffmpeg, cwd } = project(t)
  ffmpeg(
    '-f',
    'lavfi',
    '-i',
    'aevalsrc=if(lt(mod(t\\,0.5)\\,0.046)\\,0.5*sin(2*PI*440*t)\\,0):s=44100:d=2.3',
    'four.wav',
  )
  const { beats, bpm } = await media.beats(join(cwd, 'four.wav'))
  assert.equal(bpm, 120)
  assert.equal(beats.length, 5)
  for (const [index, at] of beats.entries()) assert.ok(Math.abs(at - index * 0.5) < 0.02)
  ffmpeg('-f', 'lavfi', '-i', 'anullsrc=d=1', 'quiet.wav')
  const silence = join(cwd, 'quiet.wav')
  assert.deepEqual(await media.beats(silence), { beats: [], bpm: null })
  const report = await media.soundReport(silence)
  assert.equal(report.true_peak_dbfs, null)
  assert.equal(report.silence.length, 1)
})

test('invalid edits and failed muxes leave an existing cut intact', async (t) => {
  const { scene, exportFilm, cwd, count } = editSuite(t)
  const { output } = await exportFilm([[]])
  await assert.rejects(exportFilm([[{ src: 'missing.wav' }]]), /missing.wav/)
  assert.equal(count(output), 24)
  await assert.rejects(exportFilm([[{ src: 'sfx:other' }]]), /unknown sound effect/)
  await assert.rejects(exportFilm([[{ src: 'sfx:click', at: 1 }]]), /after the last frame/)
  await assert.rejects(exportFilm([[{ src: 'sfx:click', fade_out_sec: 0.5 }]]), /needs a duration/)
  await assert.rejects(exportFilm([[{ src: 'sfx:click', bus: 'drums' }]]), /bus/)
  await assert.rejects(exportFilm([[]], { mix: { duck_db: -12 } }), /duck_db/)
  await assert.rejects(exportFilm([[]], { output: "scene's number one.mp4" }), /overwrite/)
  const invalid = (edit) =>
    media.prepare({ ...scene, overlay: [{ type: 'layer', src: 'bad source.mp4', edit }] }, options(cwd))
  await assert.rejects(invalid({ in_sec: 1, out_sec: 0.1 }), /out_sec/)
  await assert.rejects(invalid({ speed: 0 }), /speed/)
  await assert.rejects(invalid({ speed: 1e90 }), /speed/)
  await assert.rejects(invalid({ blend: { mode: 'arbitrary', src: 'bad.png' } }), /blend mode/)
  assert.equal(count(output), 24)
})
