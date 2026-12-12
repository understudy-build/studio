// A field study in three cuts, filmed from one procedural shoreline plate.
import { direct } from './director.ts'

const film = direct({
  width: 1280,
  height: 720,
  fps: 30,
  style: 'documentary',
  theme: { ink: '#fff6dc', accent: '#f2bb85' },
  mix: { music: 0.76, effects: 0.92, lufs: -17 },
})
const media = '../target/stories/'
film.audio.push({ src: media + 'tides.wav', bus: 'music', duration_sec: 11, fade_out_sec: 1.32 })
const shots = [
  { name: 'horizon', start: 0, out: 4, speed: 1, focus: [0.64, 0.53, 0.9], detail: [0.63, 0.49, 0.98] },
  {
    name: 'ripples',
    start: 4,
    out: 7,
    speed: 0.75,
    focus: [0.69, 0.776, 0.416],
    detail: [0.555, 0.796, 0.396],
  },
  {
    name: 'reflection',
    start: 7,
    out: 10,
    speed: 1,
    focus: [0.62, 0.48, 0.915],
    detail: [0.62, 0.5, 0.995],
  },
]
for (const [index, shot] of shots.entries()) {
  film.scene(shot.name, ({ clip, title, camera, style, width, height, mark }) => {
    const coast = clip('Shore', {
      src: media + 'coast.mp4',
      in: shot.start,
      out: shot.out,
      speed: shot.speed,
      sound: { bus: 'effects', volume: 0.56 },
    })
    const area = ([x, y, h]: number[]) => {
      const w = h * Math.min(1, width / height / (16 / 9))
      return coast.region([
        Math.max(0, Math.min(1 - w, x - w / 2)),
        Math.max(0, Math.min(1 - h, y - h / 2)),
        w,
        h,
      ])
    }
    camera.frame(area(shot.focus))
    camera.reveal(area(shot.detail), { at: 0, duration: coast.cue.end })
    const portrait = height > width
    if (!index) {
      const x = portrait ? 0.5 : 0.216
      title('FIELD NOTES   /   01', {
        size: height * 0.024,
        color: style.accent,
        family: 'Menlo',
        center: [x, 0.726],
        at: 0.28,
        duration: 3.17,
      })
      title('Afterglow', {
        size: height * 0.106,
        family: 'Georgia',
        weight: 400,
        center: [x, 0.82],
        at: 0.4,
        duration: 3.17,
      })
    } else {
      const text =
        index === 1 ? 'Each ripple tilts a tiny mirror.' : 'Together they draw a path of light.'
      title(text, {
        after: mark('line', { at: 0.34 }),
        center: [0.5, 0.861],
        size: height * 0.049,
        family: 'Georgia',
        weight: 400,
        duration: coast.cue.end - 0.69,
      })
    }
  })
}
export default film
