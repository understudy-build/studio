import { test } from 'node:test'
import assert from 'node:assert/strict'
import { project } from './cli.mjs'
import { writeFileSync } from 'node:fs'
import { join } from 'node:path'

test('rounded corners and transparent holes reveal the surface behind them in either draw order', (t) => {
  const panel = {
    name: 'mark',
    position: [0, 0, 0.2],
    size: [2, 2],
    corner_radius: 1,
    textures: [{ src: 'ring.svg' }],
  }
  const wall = { name: 'wall', position: [0, 0, 0], size: [6, 6], color: '#1040ff' }
  const { cwd, scene, write, stage, rgb } = project(t)
  writeFileSync(
    join(cwd, 'ring.svg'),
    '<svg xmlns="http://www.w3.org/2000/svg" width="160" height="160"><path fill="red" fill-rule="evenodd" d="M0 0H160V160H0Z M60 60H100V100H60Z"/></svg>',
  )
  for (const surfaces of [
    [panel, wall],
    [wall, panel],
  ]) {
    write('stage.json', { ...scene, surfaces })
    stage('--frame', '0', '-o', 'still.png')
    const data = rgb('still.png')
    const pixel = (x, y) => [...data.subarray((128 * y + x) * 3, (128 * y + x + 1) * 3)]
    assert.ok(pixel(64, 64)[2] > 240 && pixel(64, 64)[0] < 50, 'blue through transparent hole')
    assert.ok(pixel(14, 14)[2] > 240 && pixel(14, 14)[0] < 50, 'blue outside the circle')
    assert.ok(pixel(64, 43)[0] > 240, 'red inside the circle')
  }
})
