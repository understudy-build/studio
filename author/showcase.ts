import { defineFilm, easeOut, spring } from './studio.ts'

const film = defineFilm({ width: 1280, height: 720, fps: 30, duration: 4, background: '#e9edf3' })
film.screen('inbox.svg', { name: 'inbox', corner_radius: 0.1 })
film.camera.distance = film.track([8.2, 6.4], { duration: 2, ease: spring({ bounce: 0.04 }) })
film.camera.azimuth_deg = film.track([-18, 0], { duration: 2, ease: easeOut })
film.cursor(
  [film.track([1320, 970], { at: 2, duration: 0.8 }), film.track([680, 465], { at: 2, duration: 0.8 })],
  [{ at: 3, color: '#523acc' }],
)
console.log(JSON.stringify(film))
