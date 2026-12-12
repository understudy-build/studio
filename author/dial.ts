// A small lathed level control. Replace the data URI with a local .obj to use your own mesh.
import { direct } from './director.ts'
import type { Material } from './director.ts'

const materials: Record<string, Material> = {
  shell: { color: '#35383b', metallic: 0.72, roughness: 0.43 },
  bevel: { color: '#80827e', metallic: 0.9, roughness: 0.16 },
  graphite: { color: '#16191a', metallic: 0.4, roughness: 0.6 },
  satin: { color: '#c6c7bf', metallic: 0.77, roughness: 0.29 },
  steel: { color: '#dedfdc', metallic: 0.94, roughness: 0.23 },
  groove: { color: '#555751', metallic: 0.75, roughness: 0.36 },
  tick: { color: '#f9f5e9', metallic: 0, roughness: 0.85 },
  signal: { color: '#ff5115', metallic: 0, roughness: 0.9 },
}

function dial() {
  const obj: string[] = []
  let index = 0
  function vertex(point: [number, number, number]) {
    obj.push('v ' + point.map((v) => v.toFixed(5)).join(' '))
    return ++index
  }
  function face(points: number[], paint: string) {
    obj.push('usemtl ' + paint, 'f ' + points.join(' '))
  }
  type Profile = [radius: number, height: number, paint: string]
  function lathe(profile: Profile[], steps = 128) {
    let last: number[] = []
    for (const [r, z, paint] of profile) {
      const ring = Array.from({ length: steps }, (_, i) => {
        const angle = (i * Math.PI * 2) / steps
        const radius = r - (paint === 'groove' && i % 2 ? 0.014 : 0)
        return vertex([radius * Math.cos(angle), radius * Math.sin(angle), z])
      })
      if (last.length) {
        for (let i = 0; i < steps; i++) {
          const j = (i + 1) % steps
          face([last[i], last[j], ring[j], ring[i]], paint)
        }
      } else face([...ring].reverse(), paint)
      last = ring
    }
    face(last, profile.at(-1)![2])
  }
  lathe([
    [0.95, -0.2, 'graphite'],
    [1, -0.155, 'shell'],
    [1, 0.015, 'shell'],
    [0.991, 0.026, 'bevel'],
    [0.96, 0.044, 'shell'],
    [0.946, 0.046, 'graphite'],
  ])
  lathe([
    [0.747, 0.046, 'graphite'],
    [0.729, 0.052, 'bevel'],
    [0.671, 0.054, 'graphite'],
  ])
  lathe(
    [
      [0.603, 0.055, 'graphite'],
      [0.625, 0.084, 'steel'],
      [0.625, 0.107, 'groove'],
      [0.625, 0.37, 'groove'],
      [0.628, 0.374, 'satin'],
      [0.628, 0.4, 'satin'],
      [0.6, 0.431, 'steel'],
      [0.588, 0.433, 'groove'],
      [0.58, 0.437, 'satin'],
    ],
    256,
  )
  function stripe(
    degrees: number,
    {
      r,
      length,
      width,
      z,
      paint,
    }: { r: number; length: number; width: number; z: number; paint: string },
  ) {
    const a = (degrees * Math.PI) / 180
    const points = [
      [r, -width],
      [r + length, -width],
      [r + length, width],
      [r, width],
    ]
    face(
      points.map(([d, w]) =>
        vertex([d * Math.cos(a) - w * Math.sin(a), d * Math.sin(a) + w * Math.cos(a), z]),
      ),
      paint,
    )
  }
  for (let i = 0; i <= 60; i++) {
    const major = i % 5 === 0
    stripe(240 - i * 5, {
      r: 0.785,
      length: major ? 0.112 : 0.05,
      width: major ? 0.011 : 0.005,
      z: 0.049,
      paint: i === 40 ? 'signal' : major ? 'tick' : 'bevel',
    })
  }
  stripe(40, { r: 0.31, length: 0.26, width: 0.022, z: 0.439, paint: 'signal' })
  return 'data:model/obj,' + encodeURIComponent(obj.join('\n'))
}

const film = direct({
  style: 'precision',
  mix: { lufs: -18 },
  theme: { background: '#161719', accent: '#ff672e' },
})
film.scene('gain', ({ screen, mark, camera, hold, sound, title, style }) => {
  const knob = screen('level', {
    src: dial(),
    model: { materials, yaw: [-54, 18], pitch: [30, -8], resolution: 1280 },
    size: [5, 5],
  })
  camera.frame(knob.region([0.24, 0.21, 0.53, 0.53]), { padding: 0.02 })
  camera.reveal(knob, { at: 0.25, duration: 2.6, padding: 0.086 })
  sound('sfx:note:D2', { at: 0, volume: 0.45, bus: 'music' })
  sound('sfx:note:A2', { at: 0.64, volume: 0.28, bus: 'music' })
  sound('sfx:note:E3', { at: 1.55, volume: 0.23, bus: 'music' })
  sound('sfx:whoosh', { at: 0.48, volume: 0.26 })
  const settle = mark('settle', { at: 2.65 })
  sound('sfx:note:D3', { after: settle, volume: 0.4, bus: 'music' })
  sound('sfx:click', { after: settle, volume: 0.6 })
  title('GAIN   /   08', {
    after: settle,
    center: [0.5, 0.935],
    size: 35,
    color: style.accent,
    family: 'Menlo',
    duration: 1.3,
  })
  hold(4)
})
export default film
