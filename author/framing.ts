// The same world axes, Euler order and 20.25 mm sensor height as the Studio stage.
export type Point = [number, number]
export type Vector = [number, number, number]
export type Subject = {
  readonly name: string
  center(time: number): Vector
  corners(time: number): Vector[]
}
export type Composition = {
  padding: number
  azimuth: number
  elevation: number
  roll: number
  focal: number
  aperture: number
}
export type Pose = Composition & { target: Vector; distance: number }
export type Viewport = { width: number; height: number }
export type Frame = { size: Point; position: Vector; rotation: Vector }

export function finite(value: number, label: string) {
  if (!Number.isFinite(value)) throw new RangeError(`${label} must be a finite number`)
  return value
}
export function positive(value: number, label: string) {
  if (finite(value, label) <= 0) throw new RangeError(`${label} must be positive`)
  return value
}
export function between(a: number, b: number) {
  return (t: number) => a + (b - a) * t
}
export function lerp(a: Vector, b: Vector) {
  return (t: number): Vector => [between(a[0], b[0])(t), between(a[1], b[1])(t), between(a[2], b[2])(t)]
}

const rad = Math.PI / 180
const dot = (a: Vector, b: Vector) => a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
const delta = (a: Vector, b: Vector): Vector => [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
const scaled = (v: Vector, k: number): Vector => [v[0] * k, v[1] * k, v[2] * k]
const add = (a: Vector, b: Vector): Vector => [a[0] + b[0], a[1] + b[1], a[2] + b[2]]

// [0,0] is the top left of the source image, independent of resolution.
export function locate({ size, position, rotation }: Frame, uv: Point): Vector {
  const [x, y, z] = rotation.map((d) => d * rad)
  const [sx, sy, sz] = [x, y, z].map(Math.sin)
  const [cx, cy, cz] = [x, y, z].map(Math.cos)
  const right: Vector = [cy * cz, cx * sz + sx * sy * cz, sx * sz - cx * sy * cz]
  const up: Vector = [-cy * sz, cx * cz - sx * sy * sz, sx * cz + cx * sy * sz]
  return add(position, add(scaled(right, (uv[0] - 0.5) * size[0]), scaled(up, (0.5 - uv[1]) * size[1])))
}

function axes({ azimuth, elevation, roll, focal }: Composition, viewport: Viewport) {
  const a = azimuth * rad,
    e = elevation * rad,
    r = roll * rad
  if (!(Math.abs(elevation) < 90))
    throw new RangeError('camera elevation must lie between -90 and 90 degrees')
  const forward: Vector = [-Math.cos(e) * Math.sin(a), -Math.sin(e), -Math.cos(e) * Math.cos(a)]
  const east: Vector = [Math.cos(a), 0, -Math.sin(a)]
  const north: Vector = [-Math.sin(e) * Math.sin(a), Math.cos(e), -Math.sin(e) * Math.cos(a)]
  const right = add(scaled(east, Math.cos(r)), scaled(north, Math.sin(r)))
  const up = add(scaled(east, -Math.sin(r)), scaled(north, Math.cos(r)))
  const height = 10.125 / positive(focal, 'focal length')
  return { forward, right, up, height, width: (height * viewport.width) / viewport.height }
}

// Solve the four frustum inequalities for every corner. The nearest corner of an
// oblique surface can require more distance than its projected bounding width.
export function frame(
  subjects: readonly Subject[],
  options: Composition & Viewport & { time: number },
): Pose {
  if (!subjects.length) throw new RangeError('a shot needs at least one subject')
  const { time, padding, azimuth, elevation, roll, focal, aperture } = options
  if (!(padding >= 0 && padding < 0.5)) throw new RangeError('padding must be in [0, 0.5)')
  if (!(aperture >= 0)) throw new RangeError('aperture must be nonnegative')
  const view = axes(options, options)
  const points = subjects.flatMap((s) => s.corners(time))
  const bounds = (axis: number) => {
    const values = points.map((p) => p[axis])
    return (Math.min(...values) + Math.max(...values)) * 0.5
  }
  const target: Vector = [bounds(0), bounds(1), bounds(2)]
  let distance = 0.02
  for (const point of points) {
    const v = delta(point, target),
      z = dot(v, view.forward)
    distance = Math.max(
      distance,
      Math.abs(dot(v, view.right)) / (view.width * (1 - 2 * padding)) - z,
      Math.abs(dot(v, view.up)) / (view.height * (1 - 2 * padding)) - z,
      0.021 - z,
      -z / 0.949,
    )
  }
  return {
    target,
    distance: positive(distance, 'framing distance'),
    padding,
    azimuth,
    elevation,
    roll,
    focal,
    aperture,
  }
}

export function project(point: Vector, options: { pose: Pose; viewport: Viewport }): Point {
  const { pose, viewport } = options
  const view = axes(pose, viewport)
  const v = delta(point, pose.target)
  const depth = pose.distance + dot(v, view.forward)
  if (depth <= 0) throw new RangeError('the subject is behind the camera')
  return [
    viewport.width * 0.5 * (1 + dot(v, view.right) / (depth * view.width)),
    viewport.height * 0.5 * (1 - dot(v, view.up) / (depth * view.height)),
  ]
}

// Move target and distance together. The lens stays still while focus changes.
export function rack(
  pose: Pose,
  options: { subject: Subject; time: number; progress: number; aperture: number },
): Pose {
  const view = axes(pose, { width: 1, height: 1 })
  const depth = dot(delta(options.subject.center(options.time), pose.target), view.forward)
  const shift = depth * options.progress
  return {
    ...pose,
    target: add(pose.target, scaled(view.forward, shift)),
    distance: positive(pose.distance + shift, 'focus distance'),
    aperture: between(pose.aperture, options.aperture)(options.progress),
  }
}

export function blend(a: Pose, b: Pose) {
  return (t: number): Pose => ({
    target: lerp(a.target, b.target)(t),
    distance: between(a.distance, b.distance)(t),
    padding: between(a.padding, b.padding)(t),
    azimuth: between(a.azimuth, b.azimuth)(t),
    elevation: between(a.elevation, b.elevation)(t),
    roll: between(a.roll, b.roll)(t),
    focal: between(a.focal, b.focal)(t),
    aperture: between(a.aperture, b.aperture)(t),
  })
}

export function eye(pose: Pose) {
  return delta(pose.target, scaled(axes(pose, { width: 1, height: 1 }).forward, pose.distance))
}
