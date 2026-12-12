// Alternate two release binaries on the same film. Measure whole commands,
// including process startup and all child processes. Keep I/O checks off the clock.
import assert from 'node:assert/strict'
import { execFileSync } from 'node:child_process'
import { mkdtempSync, rmSync } from 'node:fs'
import { tmpdir } from 'node:os'
import { join, resolve } from 'node:path'
import { fileURLToPath } from 'node:url'
import { parseArgs } from 'node:util'

const example = (name) => fileURLToPath(new URL('../author/' + name + '.ts', import.meta.url))
const { positionals, values } = parseArgs({
  allowPositionals: true,
  options: {
    film: { type: 'string', default: example('technical') },
    encoder: { type: 'string', default: 'x264' },
    runs: { type: 'string', default: '3' },
    from: { type: 'string', default: '82' },
    retime: { type: 'string' },
    dial: { type: 'boolean' },
  },
})
assert.equal(
  positionals.length,
  2,
  'node examples/benchmark.mjs BEFORE AFTER [--film path] [--from n] [--encoder x264|videotoolbox] [--runs n] [--retime scene.mark=seconds] [--dial]',
)
const versions = positionals.map((bin) => resolve(bin))
const film = resolve(values.film)
const runs = Number(values.runs)
const from = Number(values.from)
assert.ok(Number.isInteger(runs) && runs > 0 && Number.isSafeInteger(from) && from >= 0)
const timings = new Map()
const median = (data) => {
  const sorted = data.toSorted((a, b) => a - b)
  return Math.round((sorted[Math.floor((runs - 1) / 2)] + sorted[Math.floor(runs / 2)]) / 2)
}
function measure(version, dir) {
  function run(label, { args, out, cache = label }) {
    const env = { ...process.env, STUDIO_CACHE: join(dir, cache) }
    const command = [...args, '--json']
    if (out) command.push('-o', join(dir, out))
    const start = performance.now()
    const result = execFileSync(versions[version], command.map(String), {
      env,
      encoding: 'utf8',
      maxBuffer: 24 * 1024 * 1024,
    })
    const ms = performance.now() - start
    const report = JSON.parse(result.trim().split('\n').at(-1))
    if (!timings.has(label)) timings.set(label, [[], []])
    timings.get(label)[version].push(Math.round(ms))
    return report
  }
  run('inspect', { args: ['inspect', film] })
  run('explain', { args: ['explain', film, '--frame', from + 8] })
  run('report', { args: ['review', film, '--report-only'] })
  run('review', { args: ['review', film, '--limit', 12], out: 'review.png' })
  const still = { args: ['export', film, '--frame', from + 8], out: 'still.png', cache: 'still' }
  run('still', still)
  run('repeat still', still)
  if (values.retime) {
    const edit = { args: ['diff', film, '--retime', values.retime], out: 'diff.png', cache: 'edit' }
    run('diff', edit)
    run('repeat diff', edit)
  }
  const args = ['export', film, '--encoder', values.encoder]
  const excerpt = run('excerpt', {
    args: [...args, '--from', from, '--to', from + 16],
    out: 'excerpt.mp4',
  })
  assert.equal(excerpt.frames, 16)
  const movie = { args, out: 'film.mp4', cache: 'movie' }
  run('export', movie)
  const warm = run('repeat export', movie)
  assert.ok(warm.scenes.every((scene) => scene.cached))
  run('repeat strict', { ...movie, args: [...args, '--strict'] })
  run('qc and sheet', {
    args: ['qc', join(dir, 'film.mp4'), '--film', film, '--contact-sheet', join(dir, 'qc.png')],
  })
  const draft = { args: ['draft', film], out: 'draft.mp4', cache: 'draft' }
  run('draft', draft)
  run('repeat draft', draft)
  if (values.dial)
    run('dial still', { args: ['export', example('dial'), '--mark', 'settle'], out: 'dial.png' })
}
function decoded(path) {
  return execFileSync(
    'ffmpeg',
    ['-v', 'error', '-i', path, '-map', '0:v:0', '-map', '0:a?', '-f', 'streamhash', '-'],
    { encoding: 'utf8' },
  )
    .trim()
    .split('\n')
}
for (let round = 0; round < runs; round++) {
  const dirs = versions.map(() => mkdtempSync(join(tmpdir(), 'studio-benchmark-')))
  try {
    for (const version of round % 2 ? [1, 0] : [0, 1]) {
      console.error('Round', round + 1, versions[version])
      measure(version, dirs[version])
    }
    const files = ['review.png', 'still.png', 'film.mp4', 'draft.mp4', 'qc.png', 'excerpt.mp4']
    if (values.retime) files.push('diff.png')
    if (values.dial) files.push('dial.png')
    for (const file of files) {
      const [before, after] = dirs.map((dir) => decoded(join(dir, file)))
      // Excerpts used to pass through a second lossy encode. Compare audio
      // here and check exact source frame selection in the CLI tests.
      const first = file === 'excerpt.mp4' ? 1 : 0
      assert.deepEqual(after.slice(first), before.slice(first), 'decoded streams differ for ' + file)
    }
  } finally {
    for (const dir of dirs) rmSync(dir, { recursive: true, force: true })
  }
}
for (const [command, [before, after]] of timings) {
  console.log(
    JSON.stringify({ command, before, after, before_ms: median(before), after_ms: median(after) }),
  )
}
