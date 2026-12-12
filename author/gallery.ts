import { defineFilm, spring, stagger } from './studio.ts'

const film = defineFilm({ width: 1280, height: 720, fps: 30, duration: 5, background: '#171a2a' })
film.camera.elevation_deg = 12
film.camera.distance = film.track([10, 5], { at: 1.8, duration: 2 })
for (const [index, x] of [-3.6, 0, 3.6].entries()) {
  const at = stagger(index, { gap: 0.22 })
  const y = film.track([-4, 0], { at, duration: 1.2, ease: spring() })
  film.screen('inbox.svg', {
    size: [3.4, 1.904],
    position: [x, y, 0],
    rotation_deg: [-12, -x * 4, 0],
    opacity: film.track([0, 1], { at, duration: 0.5 }),
    corner_radius: 0.075,
  })
}
console.log(JSON.stringify(film))
