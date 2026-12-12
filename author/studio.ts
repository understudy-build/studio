// Frame tracks for Studio. Times are seconds, positions are in stage units.
export type Track = number | number[] | [number, number][]
type Point = [Track, Track, Track]
type Motion = (progress: number) => number
type Timing = { at?: number; duration: number; ease?: Motion; loop?: boolean }
type Frame = { index: number; seconds: number; fps: number; count: number }
type Format = { duration: number; width?: number; height?: number; fps?: number; background?: string }
type Camera = {
  target: Point
  distance: Track
  elevation_deg: Track
  azimuth_deg?: Track
  roll_deg?: Track
  aperture?: Track
  focal_mm?: Track
}
type Screen = {
  name?: string
  size?: [number, number]
  position?: Point
  rotation_deg?: Point
  opacity?: Track
  corner_radius?: number
}
type Clip = {
  src: string
  at?: number
  start_sec?: number
  volume?: number
  fade_in_sec?: number
  loop?: boolean
} & ({ duration_sec: number; fade_out_sec?: number } | { duration_sec?: never; fade_out_sec?: never })
type Click = { at: number; sound?: string; color?: string }
type Cursor = { type: 'cursor'; x: Track; y: Track; clicks: Omit<Click, 'sound'>[] }

export const linear: Motion = (t) => t
export const easeOut: Motion = (t) => 1 - (1 - t) ** 3
export const easeInOut: Motion = (t) => (t < 0.5 ? 4 * t ** 3 : 1 - 4 * (1 - t) ** 3)

// Unit step response. Bounce is the first overshoot as a fraction of the travel.
export function spring({ bounce = 0.12 }: { bounce?: number } = {}): Motion {
  if (!(bounce >= 0 && bounce < 1)) throw new RangeError('bounce must be in [0, 1)')
  const decay = 10
  const frequency = bounce === 0 ? 0 : (-Math.PI * decay) / Math.log(bounce)
  return (t) => {
    if (t <= 0) return 0
    if (t >= 1) return 1
    const phase = frequency * t
    const response =
      frequency === 0 ? 1 + decay * t : Math.cos(phase) + (decay / frequency) * Math.sin(phase)
    return 1 - Math.exp(-decay * t) * response
  }
}

export function stagger(index: number, { at = 0, gap }: { at?: number; gap: number }) {
  return at + index * gap
}

export function defineFilm({ duration, width = 1920, height = 1080, fps = 30, background }: Format) {
  if (!Number.isInteger(fps) || fps < 1 || fps > 240) throw new RangeError('invalid fps')
  const count = Math.round(Math.fround(Math.fround(duration) * fps))
  if (!Number.isSafeInteger(count) || count < 1)
    throw new RangeError('duration must span at least a frame')

  const camera: Camera = { target: [0, 0, 0], distance: 6.4, elevation_deg: 0 }
  const surfaces: (Screen & { textures: { src: string }[] })[] = []
  const overlay: Cursor[] = []
  const audio: Clip[] = []

  function sample(value: (frame: Frame) => number): number[] {
    return Array.from({ length: count }, (_, index) => {
      const result = value({ index, seconds: index / fps, fps, count })
      if (!Number.isFinite(result)) throw new RangeError(`invalid sample at frame ${index}`)
      return result
    })
  }

  function track([from, to]: [number, number], timing: Timing) {
    const { at = 0, duration: span, ease = easeInOut, loop = false } = timing
    if (!Number.isFinite(span) || span <= 0) throw new RangeError('invalid motion duration')
    return sample(({ index }) => {
      // Work in frames so an exact loop boundary starts the next cycle.
      const elapsed = Math.max(0, index - at * fps)
      const length = span * fps
      const t = loop ? (elapsed % length) / length : Math.min(1, elapsed / length)
      return from + (to - from) * ease(t)
    })
  }

  function screen(src: string, options: Screen = {}) {
    const name = options.name ?? `screen-${surfaces.length + 1}`
    if (surfaces.some((s) => s.name === name)) throw new Error(`duplicate screen: ${name}`)
    const surface: Screen & { textures: { src: string }[] } = {
      ...options,
      name,
      size: options.size ?? [5, 2.8],
      position: options.position ?? [0, 0, 0],
      textures: [{ src }],
    }
    surfaces.push(surface)
    return surface
  }

  function cursor([x, y]: [Track, Track], clicks: Click[] = []) {
    const cues = clicks.map(({ sound, ...click }) => {
      if (sound) audio.push({ src: sound, at: click.at })
      return click
    })
    overlay.push({ type: 'cursor', x, y, clicks: cues })
  }

  return {
    camera,
    screen,
    sample,
    track,
    cursor,
    audio,
    toJSON() {
      return { width, height, fps, duration_sec: duration, background, camera, surfaces, overlay, audio }
    },
  }
}
