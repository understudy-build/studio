// Run sh examples/stories.sh to produce both dialogue files and the score.
import { direct } from './director.ts'
import { linear } from './studio.ts'

export const dialogue = [
  'The Moon passes between Earth and the Sun.',
  "For a moment, we can see the Sun's faint corona.",
]
const media = '../target/stories/'
const film = direct({
  width: 1280,
  height: 720,
  fps: 30,
  style: 'editorial',
  theme: { background: '#060a11', ink: '#fffbef', accent: '#ffcf7e' },
  mix: { music: 0.65, voice: 1, duck_db: 9, lufs: -17 },
})
film.audio.push({
  src: media + 'tides.wav',
  bus: 'music',
  fade_in_sec: 0.2,
  duration_sec: 10,
  fade_out_sec: 1.15,
})

// An original model of the Sun's disk and its corona. The light sits on a plane
// behind the Moon so the occultation comes from the actual projected geometry.
function sky(total: boolean) {
  let seed = 73
  const random = () => (seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0) / 4294967296
  const stars = Array.from(
    { length: 350 },
    () =>
      `<circle cx="${random() * 1600}" cy="${random() * 900}" r="${0.25 + random()}" fill="#b9c9e6" opacity="${random() * 0.72}"/>`,
  )
  const rays = Array.from({ length: 950 }, () => {
    const angle = random() * 2 * Math.PI
    const radius = 175 + random() ** 3 * 155 * (0.3 + 0.7 * Math.cos(angle * 2) ** 2)
    const x = 800 + Math.cos(angle) * radius,
      y = 450 + Math.sin(angle) * radius
    const bend = (random() - 0.5) * 0.24
    return `<path d="M800 450 Q${800 + Math.cos(angle + bend) * 165} ${450 + Math.sin(angle + bend) * 165} ${x} ${y}" stroke="#cde3ff" stroke-width="${1 + random() * 3}" opacity="${random() * 0.057}"/>`
  })
  const stops = total
    ? [
        [0, '#ffffff'],
        [0.412, '#fffffd'],
        [0.433, '#dfecff'],
        [0.492, '#6684ad'],
        [0.61, '#1f3554'],
        [0.8, '#0c1525'],
        [1, '#060a11'],
      ]
    : [
        [0, '#fff6bc'],
        [0.393, '#ffb538'],
        [0.411, '#ff962d'],
        [0.414, '#fffde0'],
        [0.426, '#ff912a'],
        [0.458, '#973d1b'],
        [0.536, '#482417'],
        [0.72, '#161622'],
        [1, '#060a11'],
      ]
  const svg = `<svg xmlns="http://www.w3.org/2000/svg" width="1600" height="900">
    <radialGradient id="sun">${stops.map(([offset, color]) => `<stop offset="${offset}" stop-color="${color}"/>`).join('')}</radialGradient>
    <rect width="1600" height="900" fill="#060a11"/><circle cx="800" cy="450" r="400" fill="url(#sun)"/>
    ${stars.join('')}${total ? rays.join('') : ''}</svg>`
  return 'data:image/svg+xml,' + encodeURIComponent(svg)
}
const span = 5
for (const [i, name] of ['transit', 'totality'].entries()) {
  const total = i === 1
  film.scene(name, ({ camera, screen, card, mark, sound, title, captions, hold, width, height }) => {
    const night = screen('Sun', { src: sky(total), size: [16, 9] })
    const moon = card('Moon', {
      size: [3.38, 3.38],
      radius: 1.69,
      color: '#03060c',
      position: [total ? 0 : -3.7, 0, 0.005],
    })
    const fraction = Math.min(1, width / height / (16 / 9))
    const view = (span: number) =>
      night.region([0.5 - 0.5 * fraction * span, 0.5 - 0.5 * span, fraction * span, span])
    camera.frame(view(0.99), { padding: 0 })
    if (!total) moon.move([0, 0, 0.005], { at: 0.14, duration: 4.7, ease: linear })
    else camera.reveal(view(0.865), { at: 0, duration: 4.76, padding: 0 })
    title(total ? 'Totality' : 'Solar eclipse', {
      size: height * 0.071,
      weight: 400,
      center: [0.5, 0.115],
      duration: 4.91,
    })
    const cue = mark('voice', { at: 0.84 })
    sound(media + name + '.wav', { after: cue, bus: 'voice' })
    const text =
      width < height
        ? total
          ? ['For a moment, we can see', 'the Sun’s faint corona.']
          : ['The Moon passes', 'between Earth and the Sun.']
        : [dialogue[i]]
    const length = (total ? 3.7 : 3.18) / text.length
    captions(
      text.map((line, n) => ({
        text: line,
        start: cue.at + n * length,
        end: cue.at + (n + 1) * length,
      })),
      {
        family: 'Arial',
        weight: 500,
        size: height * 0.037,
        center: [0.5, 0.882],
      },
    )
    hold(span)
  })
}
export default film
