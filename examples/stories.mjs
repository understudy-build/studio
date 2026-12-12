// Make real source media without stock footage, npm dependencies or network calls.
import { spawn, execFileSync } from 'node:child_process'
import { once } from 'node:events'
import { writeFileSync, mkdirSync, mkdtempSync, renameSync, rmSync } from 'node:fs'
import { resolve, join } from 'node:path'
import { dialogue } from '../author/narrated.ts'

const target = resolve('target/stories')
mkdirSync(target, { recursive: true })
const work = mkdtempSync(join(target, 'take-'))
const TAU = 2 * Math.PI
let seed = 987
const noise = () => (seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0) / 2147483648 - 1
const unit = (v) => Math.max(0, Math.min(1, v))
function ffmpeg(args) {
  execFileSync('ffmpeg', ['-v', 'error', '-y', ...args], { stdio: ['pipe', 'ignore', 'inherit'] })
}

function dialogueTrack(index, path) {
  const supplied = process.argv[index + 2]
  let source = supplied && resolve(supplied)
  if (!source) {
    const apple = process.platform === 'darwin'
    source = join(work, apple ? 'speech.aiff' : 'speech.wav')
    if (apple) execFileSync('say', ['-v', 'Samantha', '-r', '150', '-o', source, dialogue[index]])
    else execFileSync('espeak-ng', ['-s', '150', '-w', source, dialogue[index]])
  }
  const span = Number(
    execFileSync('ffprobe', [
      '-v',
      'error',
      '-show_entries',
      'format=duration',
      '-of',
      'csv=p=0',
      source,
    ]),
  )
  const max = index ? 3.7 : 3.18
  if (!(span > 0 && span <= max * 1.35))
    throw new Error(`Record line ${index + 1} in about ${max} seconds`)
  ffmpeg([
    '-i',
    source,
    '-af',
    `atempo=${Math.max(1, span / max)},loudnorm=I=-18:TP=-3:LRA=9`,
    '-ar',
    '48000',
    path,
  ])
}

// Two separate recordings keep retimed location sound independent from the score.
function soundtrack(name, length) {
  const rate = 48000,
    frames = length * rate,
    bytes = Buffer.alloc(frames * 4)
  const chords = [
    [146.83, 220, 329.63, 369.99],
    [110, 164.81, 246.94, 329.63],
    [130.81, 196, 293.66, 349.23],
  ]
  let slow = 0,
    fast = 0
  for (let n = 0; n < frames; n++) {
    const t = n / rate
    let level = 0
    if (name === 'tides') {
      for (const [i, frequencies] of chords.entries()) {
        const x = unit((t - i * 3.1) / 5.7)
        if (x === 0 || x === 1) continue
        const env = Math.sin(x * Math.PI) ** 1.4
        for (const frequency of frequencies) {
          level +=
            env *
            (0.05 * Math.sin(TAU * frequency * t) + 0.024 * Math.sin(TAU * frequency * 1.002 * t + 0.13))
        }
      }
      const elapsed = t % 1.55
      const pitch = [659.25, 554.36, 493.88, 440, 523.25, 392, 293.66, 659.25][Math.floor(t / 1.55)]
      level += 0.052 * Math.sin(TAU * pitch * elapsed) * Math.exp(-2.95 * elapsed) * unit(elapsed * 55)
    } else {
      const puff = noise(),
        surf = (0.5 + 0.5 * Math.sin(1.33 * t)) ** 2
      slow += 0.023 * (puff - slow)
      fast += (0.09 + 0.18 * surf) * (puff - fast)
      level = (0.075 + 0.13 * surf) * (fast - slow) + 0.114 * slow
    }
    const edge = unit((length - t) * 1.3) * unit(t * 2.7)
    bytes.writeFloatLE(level * edge, n * 4)
  }
  return bytes
}

// A layered horizon, wave glints and a flock over the water. RGB frames stream
// directly into the source clip so no directory of temporary images is needed.
const w = 1280,
  h = 720,
  fps = 30,
  line = 385
const ridges = Array.from({ length: 4 }, (_, i) =>
  Float32Array.from({ length: w }, (_, x) => {
    const left = unit((0.65 - x / w) * 2.1)
    const right = unit((x / w - 0.73) * 5)
    const distance = left * 0.89 + right * 0.57
    let value = 0
    for (let j = 1; j <= 6; j++)
      value += (Math.sin(x * 0.007 * 2 ** j + 2.4 * i + j * j) * 32) / j ** 1.8
    return line + 6 + i * 23 - distance * (143 - i * 21 + value)
  }),
)
const layers = [
  [124, 89, 102],
  [79, 70, 95],
  [42, 53, 79],
  [21, 37, 55],
]
const sky = [
  [37, 41, 79],
  [136, 93, 131],
  [241, 145, 116],
  [255, 194, 127],
]
const glitter = Float32Array.from({ length: 8192 }, () => noise())
function birds(frame, t) {
  for (let i = 0; i < 9; i++) {
    const x0 = w * (0.16 + 0.052 * t) + i * 21
    const y0 = 136 + Math.abs(i - 4) * 12 + 14 * Math.sin(i * 1.1 + t * 0.67)
    const span = 8 + 3 * Math.sin(i * 23)
    const tilt = Math.sin(6.7 * t + i * 0.8) * 0.74
    for (let dx = -span; dx <= span; dx += 0.55) {
      const amount = Math.abs(dx) / span
      const y = y0 + tilt * span * amount - Math.sin(amount * Math.PI) * 2
      const pos = 3 * (Math.floor(y) * w + Math.floor(x0 + dx))
      for (const k of [pos, pos + 3 * w]) {
        frame[k] = 39
        frame[k + 1] = 39
        frame[k + 2] = 56
      }
    }
  }
}

function paint(frame, t) {
  const sx = w * 0.625,
    sy = 253 + t * 8.15
  const breeze = Math.floor(3 * t),
    drift = 3 * t - breeze
  let p = 0
  for (let y = 0; y < line; y++) {
    const band = (y / line) * 3,
      i = Math.floor(band),
      f = band - i
    const [red, green, blue] = sky[i].map((v, n) => v * (1 - f) + sky[i + 1][n] * f)
    const ray = Math.sin(y * 0.35) * Math.sin(y * 0.18)
    for (let x = 0; x < w; x++) {
      const d = (x - sx) ** 2 + (y - sy) ** 2
      const flare = 1 / (1 + d / 25430)
      const haze = glitter[(x * 17 + y * 3) & 8191] * 2.1 + ray * 3
      const disk = unit((5890 - d) * 0.007)
      frame[p++] = Math.min(255, red + 92 * flare + haze + 145 * disk)
      frame[p++] = Math.min(255, green + 51 * flare + haze + 87 * disk)
      frame[p++] = Math.min(252, blue + 5 * flare + haze + 98 * disk)
    }
  }
  for (let x = 0; x < w; x++) {
    for (let i = 0; i < layers.length; i++) {
      const color = layers[i]
      for (let y = Math.round(ridges[i][x]); y < line; y++) {
        const pos = (y * w + x) * 3
        frame[pos] = color[0]
        frame[pos + 1] = color[1]
        frame[pos + 2] = color[2]
      }
    }
  }
  for (let y = line; y < h; y++) {
    const z = (y - line) / (h - line),
      light = (1 - z) ** 2
    const depth = 1 / (z + 0.27)
    const wave = 2.15 * t + 16.7 * depth + Math.sin(y * depth * 0.47 + 1.6 * t)
    const angle = Math.sin(wave)
    const shift = 34 * Math.sin(wave + 2.7)
    const row = (y * 919 + 23 * breeze) & 8191
    const width = 69 + z * 93
    const step = 0.12 * depth
    for (let x = 0; x < w; x++) {
      const x0 = x - sx + shift
      const d = 1 / (1 + (x0 * x0) / (width * width))
      const j = Math.floor(x * step) + row
      const frost = glitter[j & 8191] * (1 - drift) + glitter[(j + 23) & 8191] * drift
      const crest = unit(angle * 0.47 + frost * 0.36 + 0.44)
      const glint = unit((d + crest - 1.21) * 2.35) * unit(2.7 - z * 4)
      const amber = light * (0.28 + crest * 0.7) + d * 0.34 * unit(2.7 - z * 4)
      const wash = crest * light * 32 + frost * 4
      frame[p++] = Math.min(255, 16 + 117 * amber + glint * 127 + wash)
      frame[p++] = Math.min(255, 28 + 62 * amber + glint * 139 + wash)
      frame[p++] = Math.min(255, 51 + 53 * amber + glint * 74 + wash)
    }
  }
  birds(frame, t)
}

async function coast() {
  const path = join(work, 'coast.mp4')
  const child = spawn(
    'ffmpeg',
    [
      '-v',
      'error',
      '-y',
      '-f',
      'rawvideo',
      '-pix_fmt',
      'rgb24',
      '-s',
      `${w}x${h}`,
      '-r',
      String(fps),
      '-i',
      '-',
      '-i',
      join(work, 'surf.wav'),
      '-c:v',
      'libx264',
      '-preset',
      'veryfast',
      '-crf',
      '15',
      '-pix_fmt',
      'yuv420p',
      '-c:a',
      'aac',
      path,
    ],
    { stdio: ['pipe', 'ignore', 'inherit'] },
  )
  const done = once(child, 'close')
  try {
    for (let i = 0; i < fps * 10; i++) {
      const frame = Buffer.allocUnsafe(w * h * 3)
      paint(frame, i / fps)
      if (!child.stdin.write(frame)) await once(child.stdin, 'drain')
    }
  } finally {
    child.stdin.end()
  }
  if ((await done)[0] !== 0) throw new Error('Failed to generate coast.mp4')
}

try {
  if (![2, 4].includes(process.argv.length)) throw new Error('Supply both voice files, or neither')
  dialogueTrack(0, join(work, 'transit.wav'))
  dialogueTrack(1, join(work, 'totality.wav'))
  for (const name of ['surf', 'tides']) {
    const file = join(work, name + '.raw')
    writeFileSync(file, soundtrack(name, name === 'surf' ? 10 : 11))
    ffmpeg(['-f', 'f32le', '-ar', '48000', '-ac', '1', '-i', file, join(work, name + '.wav')])
  }
  await coast()
  for (const file of ['transit.wav', 'totality.wav', 'coast.mp4', 'tides.wav'])
    renameSync(join(work, file), join(target, file))
} finally {
  rmSync(work, { recursive: true, force: true })
}
