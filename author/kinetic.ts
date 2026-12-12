import { direct } from './director.ts'
import { easeOut, spring, stagger } from './studio.ts'

const film = direct({
  style: 'kinetic',
  mix: { lufs: -17 },
  theme: { background: '#17171c', ink: '#f0ecdf', accent: '#ff684a' },
})
const count = 9

film.scene('syncopation', ({ card, style, title, camera, hold, sound, width, height }) => {
  const portrait = height > width
  const spread = portrait ? 1.4 : 2.56
  const waves = Array.from({ length: count }, (_, i) => {
    const x = (i / 4 - 1) * spread,
      span = portrait ? 0.155 : 0.31
    const delay = stagger(i, { at: 0.18, gap: 0.075 })
    const notes = ['A2', 'E3', 'A3', 'C4', 'E4', 'D4', 'C4', 'A3', 'E3']
    sound('sfx:note:' + notes[i], { at: delay, volume: i % 3 === 0 ? 0.34 : 0.17, bus: 'music' })
    const bar = card('pulse-' + i, {
      color: i % 3 === 0 ? style.accent : style.ink,
      size: [span, 1.08],
      radius: span * 0.5,
      opacity: 0,
      position: [x, -0.1, 0],
    })
    bar.show({ at: delay, duration: 0.22 })
    const peak = bar.move([x, 0.32 * Math.sin(i * 0.94) + 0.16, 0], {
      at: delay,
      duration: 0.68,
      ease: spring(),
    })
    bar.turn([0, 0, -20], { at: delay, duration: 0.52, ease: easeOut })
    bar.move([x, 0, 0], { after: peak, duration: 0.46 })
    bar.turn([0, 0, 0], { at: 1.64 + i * 0.03, duration: 0.47 })
    bar.hide({ at: 2.16 + i * 0.028, duration: 0.32 })
    return bar
  })
  camera.frame(waves, { padding: portrait ? 0.13 : 0.19 })
  sound('sfx:whoosh', { at: 0.03, volume: 0.34 })
  title('TEMPO', { center: [0.5, 0.18], size: 115, duration: 2.56 })
  title('01    /    OFF BEAT', {
    center: [0.5, 0.815],
    family: 'Menlo',
    size: 24,
    duration: 2.56,
    at: 0.23,
    color: style.accent,
  })
  hold(2.84)
})

film.scene('resolution', ({ vector, camera, title, style, hold, sound }) => {
  const mark = vector('stroke', {
    path: 'M 10 70 L 67 15 L 124 70 L 181 15 L 238 70',
    stroke: style.accent,
    viewBox: [0, 0, 248, 85],
    weight: 11,
    draw: { duration: 0.77, length: 317 },
  })
  camera.frame(mark, { padding: 0.26 })
  title('02    /    IN TIME', {
    center: [0.5, 0.815],
    family: 'Menlo',
    size: 24,
    color: style.accent,
    duration: 2.11,
  })
  title('TOGETHER', { center: [0.5, 0.18], size: 115, at: 0.2, duration: 1.9 })
  for (const [i, pitch] of ['G3', 'A3', 'C4', 'D4'].entries()) {
    sound('sfx:note:' + pitch, { at: i * 0.19, volume: 0.22, bus: 'music' })
  }
  sound('sfx:note:A2', { at: 0.76, volume: 0.45, bus: 'music' })
  sound('sfx:chime', { at: 0.76, volume: 0.46 })
  mark.hide({ at: 1.91, duration: 0.33 })
  hold(2.37)
})
export default film
