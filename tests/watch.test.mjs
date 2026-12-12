import { test } from 'node:test'
import { spawn } from 'node:child_process'
import { createInterface } from 'node:readline'
import { once } from 'node:events'
import { writeFileSync } from 'node:fs'
import { join } from 'node:path'
import assert from 'node:assert/strict'
import { binary, project } from './cli.mjs'

test(
  'live review seeks, reloads inputs, and keeps the last image across invalid edits',
  { timeout: 20000 },
  async (t) => {
    const { cwd, write, scene, rgb } = project(t, {
      surfaces: [{ name: 'page', size: [3, 3], position: [0, 0, 0], textures: [{ src: 'page.svg' }] }],
    })
    const paint = (color) =>
      writeFileSync(
        join(cwd, 'page.svg'),
        `<svg xmlns="http://www.w3.org/2000/svg" width="64" height="64"><rect width="64" height="64" fill="${color}"/></svg>`,
      )
    paint('red')
    const child = spawn(
      binary,
      ['stage', 'stage.json', '--watch', '--json', '--frame', '1', '-o', 'live.png'],
      { cwd },
    )
    t.after(() => child.kill())
    const lines = createInterface({ input: child.stdout })[Symbol.asyncIterator]()
    async function next() {
      const { value } = await lines.next()
      return JSON.parse(value)
    }
    assert.equal((await next()).frame, 1)
    child.stdin.write('+\n50%\n')
    assert.equal((await next()).frame, 2)
    assert.equal((await next()).frame, 24)
    const before = rgb('live.png')
    assert.ok(before[0] > 240)
    write('stage.json', { ...scene, fps: 0 })
    assert.equal((await next()).event, 'error')
    assert.deepEqual(rgb('live.png'), before)
    write('stage.json', { ...scene, width: 160 })
    assert.equal((await next()).frame, 24)
    assert.equal(rgb('live.png').length, 160 * 128 * 3)
    paint('blue')
    assert.equal((await next()).frame, 24)
    assert.ok(rgb('live.png')[2] > 240)
    write('stage.json', { ...scene, duration_sec: 0.25 })
    assert.equal((await next()).frame, 5)
    child.stdin.end('q\n')
    assert.equal((await once(child, 'close'))[0], 0)
  },
)

test('live preview refuses to overwrite an input image', (t) => {
  const { studio, ffmpeg, rgb } = project(t, {
    surfaces: [{ name: 'page', size: [3, 3], position: [0, 0, 0], textures: [{ src: 'page.png' }] }],
  })
  ffmpeg('-f', 'lavfi', '-i', 'color=c=red:s=64x64', '-frames:v', '1', 'page.png')
  const before = rgb('page.png')
  assert.throws(
    () => studio('stage', 'stage.json', '--watch', '-o', './page.png'),
    /cannot replace an input/,
  )
  assert.deepEqual(rgb('page.png'), before)
})
