import { execFileSync } from 'node:child_process'
import { mkdtempSync, writeFileSync, rmSync } from 'node:fs'
import { join, resolve } from 'node:path'
import { tmpdir } from 'node:os'

export const binary = resolve(process.env.STUDIO ?? 'target/debug/studio')

export function project(t, overrides = {}) {
  const cwd = mkdtempSync(join(tmpdir(), 'studio-test-'))
  t.after(() => rmSync(cwd, { force: true, recursive: true }))
  const run = (bin, ...args) => execFileSync(bin, args, { cwd, stdio: 'pipe', timeout: 30000 })
  const raw = (...args) => run(binary, ...args)
  const studio = (...args) => raw(...args).toString()
  const write = (name, data) => writeFileSync(join(cwd, name), JSON.stringify(data))
  const scene = {
    width: 128,
    height: 128,
    fps: 24,
    duration_sec: 2,
    camera: { target: [0, 0, 0], distance: 4, elevation_deg: 0 },
    surfaces: [],
    ...overrides,
  }
  write('stage.json', scene)
  const stage = (...args) => studio('stage', 'stage.json', '--grain', '0', '--vignette', '0', ...args)
  const ffmpeg = (...args) => run('ffmpeg', '-v', 'error', ...args)
  const rgb = (path) => ffmpeg('-i', path, '-pix_fmt', 'rgb24', '-f', 'rawvideo', '-')
  const count = (path) =>
    Number(
      run(
        'ffprobe',
        '-v',
        'error',
        '-select_streams',
        'v:0',
        '-show_entries',
        'stream=nb_frames',
        '-of',
        'csv=p=0',
        path,
      ),
    )
  return { cwd, raw, studio, write, scene, stage, ffmpeg, rgb, count }
}
