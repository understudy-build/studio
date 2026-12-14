// Named scenes compile independently to ordinary Studio stages. Only authoring uses seconds.
import { easeInOut, easeOut, linear } from './studio.ts'
import { between, blend, eye, finite, frame, lerp, locate, positive, project, rack } from './framing.ts'
import type { Composition, Point, Pose, Subject, Vector, Viewport } from './framing.ts'

type Style = {
  background: string
  ink: string
  accent: string
  family: string
  weight: number
  padding: number
  aperture: number
  focal: number
  rise: number
  beat: number
}
export const styles = {
  editorial: {
    background: '#f7f4ed',
    ink: '#252521',
    accent: '#aa4326',
    family: 'Georgia',
    weight: 400,
    padding: 0.115,
    aperture: 0.013,
    focal: 48,
    rise: 0.58,
    beat: 0.085,
  },
  precision: {
    background: '#111317',
    ink: '#eaeef5',
    accent: '#79c6ff',
    family: 'Helvetica Neue',
    weight: 500,
    padding: 0.14,
    aperture: 0.056,
    focal: 70,
    rise: 0.42,
    beat: 0.044,
  },
  technical: {
    background: '#111522',
    ink: '#f0f3ff',
    accent: '#9e8aff',
    family: 'Menlo',
    weight: 700,
    padding: 0.085,
    aperture: 0.012,
    focal: 40,
    rise: 0.32,
    beat: 0.055,
  },
  documentary: {
    background: '#161714',
    ink: '#fffdf8',
    accent: '#e9bc76',
    family: 'Arial',
    weight: 400,
    padding: 0,
    aperture: 0,
    focal: 42,
    rise: 0.44,
    beat: 0.032,
  },
  kinetic: {
    background: '#1d1727',
    ink: '#f5ece1',
    accent: '#eafd60',
    family: 'Helvetica Neue',
    weight: 800,
    padding: 0.068,
    aperture: 0.01,
    focal: 30,
    rise: 0.235,
    beat: 0.075,
  },
} satisfies Record<string, Style>

export type Cue = { readonly at: number; readonly end: number }
type When = ({ at?: number; after?: never } | { after: Cue; at?: never }) & { delay?: number }
type Motion = When & { duration?: number; ease?: (progress: number) => number }
export type Edit = {
  in_sec?: number
  out_sec?: number
  speed?: number
  mask?: string
  blend?: {
    src: string
    mode: 'normal' | 'multiply' | 'screen' | 'overlay' | 'addition'
    opacity?: number
  }
}
export type Material = { color?: string; metallic?: number; roughness?: number }
export type Model = {
  resolution?: number
  yaw?: number | [number, number]
  pitch?: number | [number, number]
  material?: Material
  materials?: Record<string, Material>
}
export type Param =
  | number
  | ((time: number, frame: number) => number)
  | number[]
  | [number, number][]
export type Compute = {
  entry?: string
  workgroups: [number, number, number]
  stateFloats?: number
  substeps?: number
  warmupFrames?: number
}
export type ShaderOptions = {
  entry?: string
  compute?: Compute
  params?: Param[]
}
export type Producer = {
  command?: string[]
  files?: string[]
  resolution?: [number, number]
  stateful?: boolean
  warmup_frames?: number
  pixel_format?: 'rgba8' | 'rgba16f'
  dof?: boolean
  tone?: 'neutral' | 'film'
  halation?: number
  params?: Record<string, Scalar | [number, number][]>
}
export type Texture = {
  src: string
  from?: number
  start_sec?: number
  fps?: number
  loop?: boolean
  edit?: Edit
  model?: Model
  producer?: Producer
}
type Sound = {
  start_sec?: number
  volume?: number
  fade_in_sec?: number
  loop?: boolean
  bus?: 'music' | 'voice' | 'effects'
  speed?: number
} & ({ duration_sec: number; fade_out_sec?: number } | { duration_sec?: never; fade_out_sec?: never })
export type Clip = Sound & { src: string; at?: number }
type Mix = { music?: number; voice?: number; effects?: number; duck_db?: number; lufs?: number }
export type Treatment = 'wide' | 'macro' | 'orbit'
export type Format = Partial<Viewport> & {
  camera?: Treatment
  fps?: number
  style?: keyof typeof styles
  theme?: Partial<Style>
  fonts?: string[]
  mix?: Mix
  minTextSize?: number
  maxCameraSpeed?: number
}
type Settings = Viewport & {
  camera?: Treatment
  fps: number
  style: Style
  fonts: string[]
  minTextSize: number
  maxCameraSpeed?: number
}
type Placement = {
  size?: Point
  position?: Vector
  rotation?: Vector
  radius?: number
  opacity?: number
}
type Paint = { color: string } | { textures: Texture[] }
type Title = When & {
  center?: Point
  family?: string
  size?: number
  weight?: number
  color?: string
  duration?: number
  stagger?: number
  rise?: number
  underline?: boolean
  marker?: boolean
}
type Caption = { text: string; start: number; end: number }
type Action = (window: Cue, time: number) => number
const unit = (n: number) => Math.max(0, Math.min(1, n))
const progress: Action = ({ at, end }, time) =>
  time < at ? 0 : time >= end ? 1 : (time - at) / (end - at)
type Scalar = number | number[]
const field = <T>(frames: T[], get: (value: T) => number): Scalar => {
  const first = finite(get(frames[0]), 'track sample')
  if (frames.every((it) => get(it) === first)) return first
  return frames.map((value) => finite(get(value), 'track sample'))
}
function compileParam(param: Param, times: number[]): Scalar | [number, number][] {
  if (typeof param === 'function') {
    return field(
      times.map((t, i) => ({ t, i })),
      ({ t, i }) => param(t, i),
    )
  }
  if (typeof param === 'number') return finite(param, 'param value')
  return param
}
function xyz<T>(frames: T[], get: (value: T) => Vector) {
  return [0, 1, 2].map((axis) => field(frames, (it) => get(it)[axis]))
}

function schedule(fps: number) {
  const events = new Set<Cue>()
  let playhead = 0,
    last = 0
  const snap = (seconds: number) => Math.round(finite(seconds, 'event time') * fps) / fps
  function start(when: When) {
    if (when.after && !events.has(when.after)) throw new Error('an event must belong to this scene')
    if (when.after && when.at !== undefined) throw new Error('choose either at or after')
    const time = (when.at ?? when.after?.end ?? playhead) + (when.delay ?? 0)
    if (time < 0) throw new RangeError('event precedes scene start')
    return snap(time)
  }
  function event(when: When, duration = 0) {
    const at = start(when)
    if (duration < 0) throw new RangeError('duration must be nonnegative')
    const end = snap(at + duration)
    if (duration > 0 && end <= at) throw new RangeError('event must span at least one frame')
    const cue = Object.freeze({ at, end })
    events.add(cue)
    last = Math.max(last, end, at + 1 / fps)
    return cue
  }
  function hold(seconds: number) {
    const cue = event({}, positive(seconds, 'hold'))
    playhead = cue.end
    return cue
  }
  function wait(cue: Cue) {
    playhead = Math.max(playhead, start({ after: cue }))
  }
  function times() {
    const count = Math.round(last * fps)
    if (count < 1 || count > 1_000_000)
      throw new RangeError('scene must contain 1 to 1000000 frames, use hold(seconds) to set its length')
    return Array.from({ length: count }, (_, i) => i / fps)
  }
  return { start, event, hold, wait, times }
}
type Timeline = ReturnType<typeof schedule>

function active<T extends { at: number }>(events: T[], time: number): T | undefined {
  let lo = 0,
    hi = events.length
  while (lo < hi) {
    const mid = Math.floor((lo + hi) / 2)
    if (events[mid].at <= time) lo = mid + 1
    else hi = mid
  }
  return events[lo - 1]
}

function channel<T>(initial: T, interpolate: (from: T, to: T) => (t: number) => T) {
  const entries: { at: number; cue: Cue; sample: (t: number) => T }[] = []
  let current = initial
  function set(value: T, opts: { cue: Cue; ease?: (p: number) => number }) {
    const { cue, ease = easeInOut } = opts
    if (entries.length && entries[entries.length - 1].cue.end > cue.at)
      throw new Error('overlapping or unordered moves on the same property')
    const fn = interpolate(current, value)
    entries.push({ at: cue.at, cue, sample: (t) => fn(ease(progress(cue, t))) })
    current = value
    return cue
  }
  function value(t: number) {
    const entry = active(entries, t)
    return entry ? entry.sample(t) : initial
  }
  return { set, value }
}

export type Plane = Subject & {
  readonly size: Point
  region(bounds: [number, number, number, number]): Subject
  move(to: Vector, options?: Motion): Cue
  turn(to: Vector, options?: Motion): Cue
  hide(options?: Motion): Cue
  show(options?: Motion): Cue
  opacity(time: number): number
}

function createPlane(name: string, options: Placement & { clock: Timeline; paint: Paint }) {
  const {
    clock,
    paint,
    size = [5, 2.8],
    position = [0, 0, 0],
    rotation = [0, 0, 0],
    opacity = 1,
    radius = 0,
  } = options
  for (const n of size) positive(n, 'subject size')
  if (!(radius >= 0 && radius <= Math.min(...size) / 2))
    throw new RangeError(`invalid corner radius for ${name}`)
  if (!(opacity >= 0 && opacity <= 1)) throw new RangeError('opacity must be in [0, 1]')
  const place = channel<Vector>(position, lerp)
  const angle = channel<Vector>(rotation, lerp)
  const alpha = channel<number>(opacity, between)
  function region([x, y, w, h]: [number, number, number, number]): Subject {
    if (!(x >= 0 && y >= 0 && w > 0 && h > 0 && x + w <= 1 && y + h <= 1))
      throw new RangeError(`region outside ${name}`)
    function source(t: number) {
      return { position: place.value(t), rotation: angle.value(t), size }
    }
    return {
      name,
      center: (t) => locate(source(t), [x + w / 2, y + h / 2]),
      corners: (t) => {
        const area = source(t)
        return [
          locate(area, [x, y]),
          locate(area, [x + w, y]),
          locate(area, [x + w, y + h]),
          locate(area, [x, y + h]),
        ]
      },
    }
  }
  function motion(opts: Motion, duration: number) {
    return { cue: clock.event(opts, opts.duration ?? duration), ease: opts.ease }
  }
  const subject: Plane = {
    ...region([0, 0, 1, 1]),
    size,
    region,
    move: (to, opts = {}) => place.set(to, motion(opts, 0.65)),
    turn: (to, opts = {}) => angle.set(to, motion(opts, 0.65)),
    hide: (opts = {}) => alpha.set(0, motion(opts, 0.2)),
    show: (opts = {}) => alpha.set(1, motion(opts, 0.2)),
    opacity: alpha.value,
  }
  function compile(times: number[]) {
    return {
      name,
      size,
      position: xyz(times, place.value),
      rotation_deg: xyz(times, angle.value),
      opacity: field(times, alpha.value),
      corner_radius: radius,
      ...paint,
    }
  }
  return { subject, compile }
}

type Framing = When & Partial<Composition>
type Target = Subject | readonly Subject[]
function cameraRig(
  settings: Settings,
  options: { clock: Timeline; last?: Pose; sources: WeakSet<Subject> },
) {
  const { clock, last } = options
  const { width, height, style } = settings
  const defaults: Composition = {
    padding: style.padding,
    azimuth: 0,
    elevation: 0,
    roll: 0,
    aperture: style.aperture,
    focal: style.focal,
  }
  const initial: Pose = { ...defaults, target: [0, 0, 0], distance: (style.focal * 3.6) / 20.25 }
  type Shot = (from: Pose) => (time: number) => Pose
  const shots: { at: number; open: Shot }[] = []
  function put(cue: Cue, open: Shot) {
    if (shots.length && cue.at < shots[shots.length - 1].at)
      throw new Error('camera moves must be ordered')
    shots.push({ at: cue.at, open })
    return cue
  }
  function subjects(target: Target) {
    const group = 'center' in target ? [target] : target
    for (const subject of group)
      if (!options.sources.has(subject)) throw new Error('framing target must belong to this scene')
    return group
  }
  function compose(target: Target, opts: Partial<Composition>) {
    const group = subjects(target)
    const lens = { ...defaults, ...opts }
    // Refit from the original corners for every variation so pointer anchors and
    // safe margins survive foreshortening. Fixed framing freezes the subject only.
    const padding =
      settings.camera === 'wide'
        ? lens.padding + (0.5 - lens.padding) * 0.24
        : settings.camera === 'macro'
          ? lens.padding * 0.2
          : lens.padding
    return (time: number, playback = time) => {
      const azimuth =
        lens.azimuth + (settings.camera === 'orbit' ? 14 * Math.sin(playback * 1.1 - 0.92) : 0)
      return frame(group, { ...lens, padding, azimuth, width, height, time })
    }
  }
  const camera = {
    frame(target: Target, opts: Framing = {}) {
      const cue = clock.event(opts)
      const fit = compose(target, opts)
      return put(cue, () => {
        if (settings.camera === 'orbit') return (t) => fit(cue.at, t)
        const view = fit(cue.at)
        return () => view
      })
    },
    follow(target: Target, opts: Framing = {}) {
      return put(clock.event(opts), () => compose(target, opts))
    },
    orbit(target: Target, opts: Framing & Motion & { from: number; to: number }) {
      const cue = clock.event(opts, opts.duration ?? 1)
      const az = between(opts.from, opts.to)
      return put(
        cue,
        () => (t) =>
          compose(target, { ...opts, azimuth: az((opts.ease ?? easeInOut)(progress(cue, t))) })(t),
      )
    },
    reveal(target: Target, opts: Framing & Motion = {}) {
      const cue = clock.event(opts, opts.duration ?? 0.8)
      const fit = compose(target, opts)
      return put(cue, (from) => (t) => blend(from, fit(t))((opts.ease ?? easeInOut)(progress(cue, t))))
    },
    rackFocus(target: Subject, opts: Motion & { aperture?: number } = {}) {
      if (!options.sources.has(target)) throw new Error('focus target must belong to this scene')
      const cue = clock.event(opts, opts.duration ?? 0.6)
      return put(
        cue,
        (from) => (t) =>
          rack(from, {
            subject: target,
            time: t,
            progress: (opts.ease ?? easeInOut)(progress(cue, t)),
            aperture: opts.aperture ?? Math.max(style.aperture, 0.05),
          }),
      )
    },
    matchCut(target: Target) {
      if (!last || shots.length) throw new Error('a match cut must open a scene after another scene')
      // The reference pose already includes any requested camera treatment.
      return put(clock.event({ at: 0 }), () => {
        const view = frame(subjects(target), { ...last, width, height, time: 0 })
        return () => view
      })
    },
  }
  function sample(times: number[], cuts: number[]) {
    // Resolve the opening pose only once the scene has scheduled every subject move.
    let index = 0
    let pose: (t: number) => Pose = () => initial
    const frames = times.map((t) => {
      while (index < shots.length && shots[index].at <= t) {
        const shot = shots[index++]
        pose = shot.open(pose(shot.at))
      }
      return pose(t)
    })
    if (settings.maxCameraSpeed !== undefined) {
      const max = positive(settings.maxCameraSpeed, 'maximum camera speed')
      const jumps = new Set(cuts)
      for (let i = 1; i < frames.length; i++) {
        if (jumps.has(i)) continue
        const a = eye(frames[i - 1]),
          b = eye(frames[i])
        const speed = Math.hypot(...a.map((v, k) => v - b[k])) * settings.fps
        if (speed > max)
          throw new Error(`camera speed ${speed.toFixed(2)} exceeds ${max} units/sec at frame ${i}`)
      }
    }
    const camera = {
      target: xyz(frames, (p) => p.target),
      distance: field(frames, (p) => p.distance),
      elevation_deg: field(frames, (p) => p.elevation),
      azimuth_deg: field(frames, (p) => p.azimuth),
      roll_deg: field(frames, (p) => p.roll),
      focal_mm: field(frames, (p) => p.focal),
      aperture: field(frames, (p) => p.aperture),
    }
    return { camera, frames }
  }
  return { camera, sample }
}

type Stroke = Placement & {
  path: string
  viewBox: [number, number, number, number]
  stroke?: string
  fill?: string
  weight?: number
  draw?: Motion & { length: number }
}
function pathArt(opts: Stroke, context: { clock: Timeline; settings: Settings }) {
  const { clock, settings } = context
  const { draw, viewBox, path, weight = 2, stroke = settings.style.accent, fill = 'none' } = opts
  if (!/^[aAcChHlLmMqQsStTvVzZ0-9eE+\s,.-]+$/.test(path) || !/^\s*[mM]/.test(path))
    throw new Error('expected SVG path data beginning with M')
  for (const color of [stroke, fill])
    if (!/^(?:none|#[a-fA-F0-9]{6})$/.test(color))
      throw new Error('vector colors must be #RRGGBB or none')
  for (const n of viewBox) finite(n, 'viewBox coordinate')
  const w = positive(viewBox[2], 'vector width'),
    h = positive(viewBox[3], 'vector height')
  const cue = draw && clock.event(draw, positive(draw.duration ?? 0.75, 'draw duration'))
  const length = draw ? positive(draw.length, 'path length') : 0
  // Bound GPU texture memory on long shots. Equal dash lengths give a constant pen speed.
  const extent = draw ? 240 : 768
  const scale = extent / Math.max(w, h)
  const count = cue ? Math.min(48, Math.round((cue.end - cue.at) * settings.fps)) : 0
  const textures: Texture[] = []
  if (draw && fill !== 'none') throw new Error('animated paths must be strokes without a fill')
  for (let i = 0; i <= count; i++) {
    const t = count ? i / count : 1
    const amount = unit((draw?.ease ?? linear)(t)) * length
    const dash = draw ? ` stroke-dasharray="${finite(amount, 'draw')} ${length + 1}"` : ''
    const line =
      draw && i === 0
        ? ''
        : `<path d="${path}" fill="${fill}" stroke="${stroke}" stroke-width="${positive(weight, 'stroke width')}" stroke-linecap="round" stroke-linejoin="round"${dash}/>`
    const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="${w * scale}" height="${h * scale}" viewBox="${viewBox.join(' ')}">${line}</svg>`
    const from = i && cue ? Math.round(between(cue.at, cue.end)(t) * settings.fps) / settings.fps : 0
    textures.push({ src: 'data:image/svg+xml,' + encodeURIComponent(svg), from })
  }
  return { textures, size: opts.size ?? ([5, (5 * h) / w] as Point) }
}

function createScene(settings: Settings, context: { last?: Pose; edits?: Record<string, number> }) {
  const { last, edits = {} } = context
  const marks = new Map<string, number>()
  const { style, width, height, fps } = settings
  const clock = schedule(fps)
  const planes = new Map<string, ReturnType<typeof createPlane>>()
  const sources = new WeakSet<Subject>()
  const rig = cameraRig(settings, { clock, last, sources })
  const audio: Clip[] = []
  const overlays: ((times: number[], poses: Pose[]) => object)[] = []
  const cuts: number[] = []
  const producers: ((times: number[]) => void)[] = []
  let shaderSpec: ((times: number[]) => object) | null = null
  let background = style.background
  function register(name: string, config: Placement & { paint: Paint }) {
    if (!name.trim() || planes.has(name)) throw new Error('empty or duplicate subject name: ' + name)
    const plane = createPlane(name, { ...config, clock })
    sources.add(plane.subject)
    planes.set(name, plane)
    const region = plane.subject.region
    plane.subject.region = (rect) => {
      const area = region(rect)
      sources.add(area)
      return area
    }
    return plane.subject
  }
  function screen(name: string, options: Placement & Omit<Texture, 'from'>) {
    const { size, position, rotation, radius, opacity, ...texture } = options
    return register(name, { size, position, rotation, radius, opacity, paint: { textures: [texture] } })
  }
  function clip(
    name: string,
    options: Placement & {
      src: string
      in?: number
      out: number
      speed?: number
      sound?: Pick<Clip, 'bus' | 'volume'>
      mask?: string
      blend?: Edit['blend']
    },
  ) {
    const { src, in: start = 0, out, speed = 1, sound: track, mask, blend, ...placement } = options
    if (!(start >= 0 && out > start && speed >= 0.125 && speed <= 8))
      throw new RangeError('clip needs 0 <= in < out and speed in [0.125,8]')
    const duration = (out - start) / speed
    const cue = clock.event({ at: 0 }, duration)
    if (track) sound(src, { ...track, at: 0, start_sec: start, duration_sec: duration, speed })
    const picture = screen(name, {
      ...placement,
      size: placement.size ?? [(16 / 9) * 3, 3],
      src,
      edit: { in_sec: start, out_sec: out, speed, mask, blend },
    })
    return Object.assign(picture, { cue })
  }
  function card(name: string, options: Placement & { color: string }) {
    return register(name, { ...options, paint: { color: options.color } })
  }
  function vector(name: string, options: Stroke) {
    const { textures, size } = pathArt(options, { clock, settings })
    return register(name, { ...options, size, paint: { textures } })
  }
  function shader(src: string, options: ShaderOptions = {}) {
    if (!src.trim()) throw new Error('shader src must be non-empty')
    if (shaderSpec) throw new Error('scene can declare at most one shader pass')
    if (options.params && options.params.length > 64)
      throw new RangeError('at most 64 shader params are supported')
    shaderSpec = (times) => ({
      src,
      ...(options.entry ? { entry: options.entry } : {}),
      ...(options.compute
        ? {
            compute: {
              ...(options.compute.entry ? { entry: options.compute.entry } : {}),
              workgroups: options.compute.workgroups,
              ...(options.compute.stateFloats !== undefined
                ? { state_floats: options.compute.stateFloats }
                : {}),
              ...(options.compute.substeps !== undefined ? { substeps: options.compute.substeps } : {}),
              ...(options.compute.warmupFrames !== undefined
                ? { warmup_frames: options.compute.warmupFrames }
                : {}),
            },
          }
        : {}),
      ...(options.params?.length
        ? { params: options.params.map((p) => compileParam(p, times)) }
        : {}),
    })
  }
  function producer(
    name: string,
    options: Placement & {
      src: string
      command?: string[]
      files?: string[]
      resolution?: [number, number]
      stateful?: boolean
      warmupFrames?: number
      pixelFormat?: 'rgba8' | 'rgba16f'
      dof?: boolean
      tone?: 'neutral' | 'film'
      halation?: number
      params?: Record<string, Param>
    },
  ) {
    const {
      src,
      command,
      files,
      resolution,
      stateful,
      warmupFrames,
      pixelFormat,
      dof,
      tone,
      halation,
      params,
      ...placement
    } = options
    const config: Producer = {
      ...(command ? { command } : {}),
      ...(files?.length ? { files } : {}),
      ...(resolution ? { resolution } : {}),
      ...(stateful !== undefined ? { stateful } : {}),
      ...(warmupFrames !== undefined ? { warmup_frames: warmupFrames } : {}),
      ...(pixelFormat ? { pixel_format: pixelFormat } : {}),
      ...(dof !== undefined ? { dof } : {}),
      ...(tone ? { tone } : {}),
      ...(halation !== undefined ? { halation } : {}),
    }
    const texture: Texture = { src, producer: config }
    if (params) {
      producers.push((times) => {
        config.params = Object.fromEntries(
          Object.entries(params).map(([k, v]) => [k, compileParam(v, times)]),
        )
      })
    }
    const defaultHeight = 3
    const defaultSize: Point = [(width / height) * defaultHeight, defaultHeight]
    return register(name, {
      ...placement,
      size: placement.size ?? defaultSize,
      paint: { textures: [texture] },
    })
  }
  function sound(src: string, options: When & Sound = {}) {
    const { at, after, delay, ...clip } = options
    const cue = clock.event(options, clip.duration_sec)
    audio.push({ src, ...clip, at: cue.at })
    return cue
  }

  function click(
    target: Subject,
    options: When & { sound?: string; approach?: number; color?: string } = {},
  ) {
    if (!sources.has(target)) throw new Error('click target must belong to this scene')
    const cue = clock.event(options)
    const plane = planes.get(target.name)
    const approach = Math.min(cue.at, options.approach ?? 0.42)
    if (finite(approach, 'approach') < 0) throw new RangeError('approach must be nonnegative')
    const show = cue.at - approach,
      stop = cue.at + 0.37
    clock.event({ after: cue }, Math.max(0.37, 1 / fps))
    if (options.sound) sound(options.sound, { at: cue.at, bus: 'effects' })
    overlays.push((times, poses) => {
      if (!plane || plane.subject.opacity(cue.at) <= 0)
        throw new Error(`cannot click hidden subject "${target.name}" at ${cue.at}s`)
      const hit = Math.round(cue.at * fps)
      const point = project(target.center(cue.at), { pose: poses[hit], viewport: settings })
      if (point[0] < 0 || point[0] >= width || point[1] < 0 || point[1] >= height)
        throw new Error(`cannot click offscreen subject "${target.name}" at ${cue.at}s`)
      const size = Math.max(16, Math.min(width, height) * 0.041)
      const coords = times.map((t, i) => {
        if (t < show || t >= cue.at) return point
        const destination = project(target.center(t), { pose: poses[i], viewport: settings })
        const p = 1 - easeOut((t - show) / approach)
        return [destination[0] + width * 0.13 * p, destination[1] + height * 0.17 * p]
      })
      return {
        type: 'cursor',
        size,
        x: field(coords, (q) => q[0]),
        y: field(coords, (q) => q[1]),
        opacity: field(times, (t) =>
          t < show
            ? 0
            : t < cue.at
              ? unit((t - show) / Math.min(0.1, approach))
              : unit((stop - t) / 0.19),
        ),
        clicks: [
          {
            at: cue.at,
            target: target.name,
            radius: size * 1.35,
            width: Math.max(1, size * 0.08),
            duration_sec: 0.34,
            color: options.color ?? style.accent,
          },
        ],
      }
    })
    return cue
  }
  function title(text: string, opts: Title = {}) {
    const words = text.trim().split(/\s+/)
    if (!text.trim()) throw new Error('title has no words')
    const [cx, cy] = opts.center ?? [0.5, 0.5]
    if (!(cx > 0 && cy > 0 && cx < 1 && cy < 1))
      throw new RangeError('text center must be inside the picture')
    const [sx, sy] = [Math.min(cx, 1 - cx) * 2, Math.min(cy, 1 - cy) * 2]
    const size = Math.min(
      positive(opts.size ?? Math.min(width, height) * 0.095, 'font size'),
      (width * sx * 0.89) / (Array.from(text).length * 0.64 + (opts.marker ? 1 : 0)),
      height * sy * 0.67,
    )
    if (size < settings.minTextSize)
      throw new Error(`"${text}" would shrink below ${settings.minTextSize}px. Use a shorter line.`)
    const stagger = opts.stagger ?? style.beat
    const rise = opts.rise ?? style.rise
    if (!(stagger >= 0 && rise >= 0)) throw new RangeError('title stagger and rise must be nonnegative')
    const life = opts.duration ?? Math.max(1.7, rise + words.length * stagger + 0.45)
    const cue = clock.event(opts, positive(life, 'title duration'))
    const fraction = Math.min(1, (0.75 * life) / Math.max(0.001, rise + stagger * (words.length - 1)))
    const speed = Math.max(0.001, rise * fraction)
    const start = rise ? cue.at : cue.at - 1 / fps
    overlays.push((times) => ({
      type: 'text',
      text,
      center: [cx * width, cy * height],
      font: {
        family: opts.family ?? style.family,
        size,
        weight: opts.weight ?? style.weight,
        color: opts.color ?? style.ink,
      },
      rise: {
        at: start,
        duration: speed,
        offset: rise ? size * 0.32 : 0,
        blur: rise ? size * 0.055 : 0,
      },
      stagger: stagger * fraction,
      ...(opts.marker
        ? { marker: { color: style.accent, radius: size * 0.115, gap: size * 0.28 } }
        : {}),
      ...(opts.underline
        ? { underline: { color: style.accent, offset: size * 0.62, thickness: size * 0.048 } }
        : {}),
      opacity: field(times, (t) =>
        t < cue.at || t >= cue.end ? 0 : rise ? unit((cue.end - t) / Math.min(0.16, life * 0.2)) : 1,
      ),
    }))
    return cue
  }
  function captions(lines: Caption[], opts: Omit<Title, 'duration' | 'at' | 'after' | 'delay'> = {}) {
    let last = 0
    return lines.map(({ text, start, end }) => {
      if (!(start >= last && end > start))
        throw new RangeError('captions must be ordered and non-overlapping')
      last = end
      // Round both boundaries so adjacent lines always share exactly one cut.
      const duration = (Math.round(end * fps) - Math.round(start * fps)) / fps
      return title(text, {
        size: Math.min(width, height) * 0.049,
        center: [0.5, 0.886],
        rise: 0,
        stagger: 0,
        ...opts,
        at: start,
        duration,
      })
    })
  }
  function mark(name: string, when: When = {}) {
    if (!name.trim() || name.length > 120 || name.includes('.') || marks.has(name))
      throw new Error('invalid or duplicate mark: ' + name)
    const time = Object.hasOwn(edits, name) ? { at: edits[name] } : when
    const cue = clock.event(time)
    marks.set(name, Math.round(cue.at * fps))
    return cue
  }
  function cut(when: When = {}) {
    const cue = clock.event(when)
    const index = Math.round(cue.at * fps)
    if (index < 1 || index <= (cuts.at(-1) ?? 0))
      throw new RangeError('cuts must be strictly ordered and inside the scene')
    cuts.push(index)
    return cue
  }
  function align(items: Plane[], opts: { gap?: number; center?: Vector; axis?: 'row' | 'column' } = {}) {
    const row = (opts.axis ?? (width >= height ? 'row' : 'column')) === 'row'
    const axis = row ? 0 : 1,
      center = opts.center ?? [0, 0, 0]
    const gap = opts.gap ?? 0.18
    let offset = -(items.reduce((sum, it) => sum + it.size[axis], 0) + (items.length - 1) * gap) / 2
    for (const it of items) {
      if (!sources.has(it)) throw new Error('layout items must belong to this scene')
      const position: Vector = [...center]
      position[axis] += (offset + it.size[axis] / 2) * (row ? 1 : -1)
      it.move(position, { at: 0, duration: 0 })
      offset += it.size[axis] + gap
    }
    return items
  }
  function compile() {
    const times = clock.times(),
      { frames, camera } = rig.sample(times, cuts)
    for (const finalize of producers) finalize(times)
    const stage = {
      width,
      height,
      fps,
      duration_sec: times.length / fps,
      background,
      camera,
      ...(shaderSpec ? { shader: shaderSpec(times) } : {}),
      surfaces: Array.from(planes.values(), (p) => p.compile(times)),
      overlay: overlays.map((fn) => fn(times, frames)),
      audio,
      ...(settings.fonts.length ? { fonts: settings.fonts } : {}),
      ...(cuts.length ? { cuts } : {}),
    }
    for (const name of Object.keys(edits)) if (!marks.has(name)) throw new Error('unknown mark: ' + name)
    return { stage, last: frames[frames.length - 1], marks: Object.fromEntries(marks) }
  }
  const scene = {
    style,
    width,
    height,
    fps,
    screen,
    clip,
    card,
    vector,
    shader,
    producer,
    sound,
    click,
    title,
    captions,
    mark,
    cut,
    align,
    camera: rig.camera,
    hold: clock.hold,
    wait: clock.wait,
    cue: clock.event,
    background: (color: string) => {
      background = color
    },
  }
  return { scene, compile }
}

export type Scene = ReturnType<typeof createScene>['scene']
export type { Subject, Point, Vector } from './framing.ts'
type Setup = (scene: Scene) => void
function settings(opts: Format): Settings {
  const {
    width = 1920,
    height = 1080,
    fps = 30,
    style = 'editorial',
    fonts = [],
    minTextSize = 1,
    maxCameraSpeed,
  } = opts
  for (const n of [width, height])
    if (!Number.isInteger(n) || n < 64 || n > 8192)
      throw new RangeError('dimensions must be integers between 64 and 8192')
  if (width * height > 36e6) throw new RangeError('film dimensions exceed 36 megapixels')
  if (!Number.isInteger(fps) || fps < 1 || fps > 240) throw new RangeError('invalid fps')
  if (!Object.hasOwn(styles, style)) throw new Error('unknown style: ' + style)
  if (opts.camera !== undefined && !['macro', 'wide', 'orbit'].includes(opts.camera))
    throw new Error('unknown camera treatment: ' + opts.camera)
  return {
    width,
    height,
    fps,
    camera: opts.camera,
    style: { ...styles[style], ...opts.theme },
    fonts,
    minTextSize: positive(minTextSize, 'minimum text size'),
    maxCameraSpeed,
  }
}

export function direct(options: Format = {}) {
  return createFilm(options, new Map())
}

function createFilm(options: Format, revisions: Map<string, Record<string, number>>) {
  const format = settings(options)
  const scenes = new Map<string, Setup>()
  const audio: Clip[] = []
  function copyTo(settings: Format, changes: Map<string, Record<string, number>>) {
    const copy = createFilm(settings, changes)
    for (const [name, setup] of scenes) copy.scene(name, setup)
    copy.audio.push(...audio)
    return copy
  }
  const api = {
    scene(name: string, setup: Setup) {
      if (!name.trim() || name.length > 120 || scenes.has(name) || scenes.size >= 512)
        throw new Error('empty or duplicate scene name: ' + name)
      scenes.set(name, setup)
    },
    audio,
    reframe(viewport: Viewport) {
      return copyTo({ ...options, ...viewport }, revisions)
    },
    vary(camera: Treatment) {
      return copyTo({ ...options, camera }, revisions)
    },
    retime(scene: string, edits: Record<string, number>) {
      if (!scenes.has(scene)) throw new Error('unknown scene: ' + scene)
      const changes = new Map(revisions)
      changes.set(scene, { ...revisions.get(scene), ...edits })
      return copyTo(options, changes)
    },
    toJSON() {
      if (!scenes.size) throw new Error('a film needs at least one scene')
      const { width, height, fps } = format
      let previous: Pose | undefined
      const compiled = Array.from(scenes, ([name, setup]) => {
        const { scene, compile } = createScene(format, { last: previous, edits: revisions.get(name) })
        try {
          const result: unknown = setup(scene)
          if (result instanceof Promise) throw new Error('scene setup must be synchronous')
          const { stage, last, marks } = compile()
          previous = last
          return { name, stage, ...(Object.keys(marks).length ? { marks } : {}) }
        } catch (e) {
          throw new Error(`scene "${name}": ${e instanceof Error ? e.message : String(e)}`, { cause: e })
        }
      })
      return {
        version: 1,
        width,
        height,
        fps,
        scenes: compiled,
        ...(audio.length ? { audio } : {}),
        ...(options.mix ? { mix: options.mix } : {}),
      }
    },
  }
  return api
}
