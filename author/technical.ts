import { direct } from './director.ts'

const film = direct({
  style: 'technical',
  theme: { background: '#f4f4fa', ink: '#282846', accent: '#5d4bd9' },
})

film.scene('send', ({ screen, camera, click, title, wait, hold, mark, width, height }) => {
  const portrait = width < height
  const mail = screen('Orbit', { src: 'inbox.svg', size: [5, 2.8], radius: 0.074 })
  const heading = mail.region([0.24, 0.15, 0.53, 0.26])
  const send = mail.region([0.865, 0.692, 0.028, 0.026])
  const detail = mail.region(portrait ? [0.722, 0.611, 0.235, 0.185] : [0.67, 0.502, 0.31, 0.4])
  // A single edit can shift the approach, click, camera, sound and receipt together.
  const press = mark('press', { at: 3 })
  camera.frame(portrait ? mail : heading, { azimuth: -12, padding: 0.091 })
  camera.reveal(mail, { at: 0.28, duration: 0.98, azimuth: 4 })
  camera.reveal(detail, { after: press, delay: -1.42, duration: 1.04, padding: 0.083 })
  click(send, { after: press, sound: 'sfx:click' })
  const out = mail.hide({ after: press, delay: 0.13, duration: 0.46 })
  camera.reveal(mail, { after: press, delay: 0.13, duration: 0.53, padding: 0.17 })
  wait(out)
  const receipt = mark('receipt')
  title('Message sent', { after: receipt, marker: true, duration: 1.35 })
  hold(1.62)
})

export default film
