import assert from 'node:assert/strict'
import { writeFileSync } from 'node:fs'
import { join } from 'node:path'
import { test } from 'node:test'
import { models } from '../author/runtime/model.mjs'
import { project } from './cli.mjs'

test('turntable stills and excerpts preserve the full movie’s RGBA frames and local clock', async (t) => {
  const { cwd, scene, ffmpeg } = project(t, { fps: 30, duration_sec: 1.5 })
  const src = join(cwd, 'turn.obj')
  writeFileSync(
    src,
    [
      'v -1 -1 0',
      'v 1 -1 0',
      'v 0 1 0',
      'v 0 0 .7',
      'vn 1 0 1',
      'vn 0 1 1',
      'vn 0 0 1',
      'f 1//1 2//2 4//3',
      'f 2 3 4',
      'f 3 1 4',
    ].join('\n'),
  )
  const model = { resolution: 768, yaw: [-75, 75], pitch: [10, 30] }
  async function render({ texture, ...options } = {}) {
    const turn = { src, model, ...texture }
    const stage = { ...scene, surfaces: [{ textures: [turn] }] }
    await models(stage, { cache: cwd, ...options })
    return turn.src
  }
  function hashes(file, filter = 'null') {
    return ffmpeg(
      '-i',
      file,
      '-vf',
      filter,
      '-fps_mode',
      'passthrough',
      '-pix_fmt',
      'rgba',
      '-f',
      'framemd5',
      '-',
    )
      .toString()
      .trim()
      .split('\n')
      .filter((line) => !line.startsWith('#'))
      .map((line) => line.split(',').at(-1).trim())
  }
  const movie = hashes(await render())
  assert.equal(movie.length, 45)
  assert.notEqual(movie[0], movie[10])
  assert.deepEqual(hashes(await render({ metadata: true })), [movie[0]])
  const still = await render({ frame: 13, texture: { from: 0.1 } })
  assert.deepEqual(hashes(still), [movie[10]])
  writeFileSync(still, 'corrupt')
  assert.deepEqual(hashes(await render({ frame: 10 })), [movie[10]])
  const clip = await render({ range: { from: 13, to: 42 }, texture: { from: 0.1, loop: true } })
  assert.equal(hashes(clip).length, 29)
  assert.deepEqual(hashes(clip, 'fps=30,trim=start_frame=10:end_frame=39'), movie.slice(10, 39))
  assert.deepEqual(hashes(await render({ frame: 12, texture: { start_sec: 0.1 } })), movie)
  await assert.rejects(
    render({ metadata: true, texture: { model: { ...model, pitch: [45] } } }),
    /angles require two endpoints/,
  )
})
