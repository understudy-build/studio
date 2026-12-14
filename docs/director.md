# Direct a film with TypeScript

Give each scene a name, point the camera at a subject, and attach events to a cue. Moving that cue moves the events that depend on it. Studio compiles the result to ordinary stages with local frame numbers.

```sh
studio init film
cd film
studio inspect technical.ts --json
studio review technical.ts -o send.png
studio explain technical.ts --mark press --retime send.press=3.5 --json
studio export technical.ts --mark press --retime send.press=3.5 -o late.png
studio draft kinetic.ts --aspect portrait -o type.mp4
```

[technical.ts](../author/technical.ts) includes the artwork and a click sound. [kinetic.ts](../author/kinetic.ts) builds every shape from code. The scripts use Node 24 and the authoring files written by `init`. Run only scripts you trust. Even an inspection executes the module. Use a frozen JSON film to share a render without running code.

## Make one edit move the entire interaction

Save this as `mail.ts` beside `technical.ts`. All paths resolve relative to the film script.

```ts
import { direct } from './director.ts'

const film = direct({ style: 'technical', fps: 30 })
film.scene('send', ({ screen, camera, mark, click, wait, title, hold }) => {
  const panel = screen('Inbox', { src: 'inbox.svg', size: [5, 2.8] })
  const button = panel.region([0.865, 0.692, 0.028, 0.026])
  const press = mark('press', { at: 3 })

  camera.frame(panel)
  camera.reveal(panel.region([0.67, 0.5, 0.31, 0.4]), {
    after: press, delay: -1.42, duration: 1.04,
  })
  click(button, { after: press, sound: 'sfx:click' })
  const exit = panel.hide({ after: press, delay: 0.13, duration: 0.46 })
  wait(exit)
  title('Message sent', { after: mark('receipt'), marker: true })
  hold(2)
})
export default film
```

At 30 fps, `--retime send.press=3.5` moves the click from frame 90 to 105. The approach, camera move, sound and receipt shift by 15 frames. The opening remains fixed. To keep the revision in source, edit the mark or export `film.retime('send', { press: 3.5 })`.

- Each scene starts at zero seconds. A call schedules an action at the current playhead unless you supply `at` or `after`. The two options are mutually exclusive. `delay` adds seconds and may be negative.
- Actions return a cue with `at` and `end` in seconds rounded to the nearest frame. `after` uses the cue's end. Use `cue({ after: lead }, 0.5)` for a timed interval and `mark(name, when)` for a named instant. A mark records a zero-based frame within its scene.
- Only `hold(seconds)` and `wait(cue)` move the playhead. The first advances it by a duration. The second advances it to a cue's end if that lies ahead. Parallel events can share a start time.
- The latest event end or playhead sets the scene length. An instant reserves one frame. A sound without `duration_sec` plays until its source or scene ends. Leave room for its tail with `hold`.
- Scenes join at hard cuts. Use `cut({ at: 1 })` to declare a deliberate jump inside a scene for quality checks. Schedule camera shots in time order. A new shot takes over from the previous shot. Moves on one plane property must be ordered and cannot overlap.

## Compose a shot

Each `screen`, `card`, `clip` or `vector` returns a plane. Give it a unique name, a `size` in world units, and optionally `position`, `rotation` in degrees, `radius` and `opacity`. The positive axes point right, up and toward a head-on camera. Use `move`, `turn`, `show` and `hide` with timing options, `duration` and an optional `ease` function from [studio.ts](../author/studio.ts).

`plane.region([x, y, width, height])` selects a rectangle in source fractions measured from the top left. The region follows the plane's motion. `click(region, options)` aims at its projected center, checks the hit is on screen and visible on its plane, and records the target name for review. Run `studio review --strict` to catch occlusion by other planes.

| Camera call | Result |
| --- | --- |
| `frame(subject, options)` | Fit the subject at the cue and lock the shot. |
| `follow(subject, options)` | Refit the subject on each frame as it moves. |
| `orbit(subject, { from: -20, to: 8, duration: 2 })` | Follow during an arc measured in degrees. |
| `reveal(subject, { duration: 1 })` | Ease from the current pose into a following shot. |
| `rackFocus(subject, { duration: 0.6, aperture: 0.05 })` | Hold the lens in place and move the focus plane to the subject. |
| `matchCut(subject)` | Open a new scene with the last shot's angles, optics and padding fitted to the new subject. |

Framing accepts one plane, a region or an array of subjects. Set `azimuth`, `elevation` and `roll` in degrees, `focal` in millimeters, `aperture` and `padding` as a fraction of each edge below 0.5. Studio solves the perspective fit for the corners, including foreshortening. Planes outside the selected region may extend beyond the image. An animated reveal can cross the margin on its way to the new framing.

```ts
film.scene('pair', ({ card, align, camera, hold }) => {
  const a = card('First', { size: [2, 1], color: '#ab4826' })
  const b = card('Second', { size: [2, 1], color: '#2a314c' })
  camera.frame(align([a, b], { gap: 0.2 }), { padding: 0.12 })
  hold(2)
})
```

`align` lays out a row in landscape or square and a column in portrait. Override `axis` or `center` to change it. `film.reframe({ width: 1080, height: 1920 })` and `film.vary('wide')` return new films. Scene functions run again with the new dimensions or treatment, so keep them synchronous and deterministic. The treatments are `wide`, `macro` and `orbit`. Compare them with `studio variants technical.ts -o cameras.png`.

## Set the look, type and motion

`direct()` defaults to 1920 × 1080, 30 fps and the editorial style. Pick a `style` and change individual settings with `theme`. The [preset values](../author/director.ts) include background, ink, accent, family, weight, padding, aperture, focal length, title rise time and word stagger.

| Style | Starting point |
| --- | --- |
| `editorial` | Warm paper, Georgia, restrained movement |
| `precision` | Dark background, long lens, shallow focus |
| `technical` | Monospaced type and compact margins |
| `documentary` | Edge-to-edge framing and deep focus |
| `kinetic` | Heavy type, wide lens and quick entrances |

`title('Two words', { center: [0.5, 0.2], size: 96, stagger: 0.08, underline: true })` uses normalized screen coordinates and a pixel size. A title can also use `marker`, `rise`, `color`, `family` and `weight`. Use `fonts` on `direct` for local font files. Titles estimate a safe single-line size. Set `minTextSize` to fail when the estimate shrinks too far and review the rendered text in each aspect. Set `maxCameraSpeed` to limit eye travel in world units per second.

`captions([{ text: 'At dawn.', start: 0.5, end: 2 }])` burns in ordered, non-overlapping lines near the bottom. Each end time is exclusive. A second options object can override title styling. Use explicit lines to control wrapping and timing.

`vector('Line', { path: 'M 5 5 L 95 5', viewBox: [0, 0, 100, 10], weight: 3, draw: { length: 90, duration: 0.7 } })` draws a stroke over time. Give the path length in viewBox units. Animated strokes use up to 48 steps of inline SVG at 240 pixels on the longest side to bound texture memory. Static paths also support a fill. For detailed artwork, use `screen` with a local SVG or an encoded SVG data URL.

## Run a WGSL shader or external producer

Attach a native WGSL shader pass directly to a scene, or drive an external WebGL/WebGPU/native producer from Studio's camera and marks:

```ts
film.scene('clouds', ({ shader, mark, hold }) => {
  const peak = mark('peak', { at: 0.6 })
  shader('cloud.wgsl', {
    params: [(t) => 0.2 + 0.8 * Math.min(1, t / Math.max(0.1, peak.at))],
    compute: { workgroups: [16, 1, 1], stateFloats: 1024, substeps: 4, warmupFrames: 4 },
  })
  hold(2)
})

film.scene('sim', ({ producer, camera, hold }) => {
  const sim = producer('CloudSim', {
    src: 'engine.mjs',
    resolution: [1280, 720],
    pixelFormat: 'rgba16f',
    dof: true,
    tone: 'film',
    params: { density: (t) => 0.4 + 0.4 * t },
  })
  camera.frame(sim)
  hold(2)
})
```

Read [custom engines](engines.md) for the WGSL `Studio` uniform layout, stateful compute rules, `STUDIO_REQUEST`/`STUDIO_REGIONS` producer protocol, and direct `studio pipe` HDR streaming.

## Cut footage and mix sound

`clip('Beach', { src: 'beach.mp4', in: 1, out: 5, speed: 2, sound: { bus: 'effects' } })` plays two seconds from the start of the scene and trims its sound to match. The default plane is 16:9. Set `size` for other source shapes. Use `wait(shot.cue)` to continue at the clip's end. Start a new scene for the next shot.

`sound('voice.wav', { after: line, bus: 'voice' })` places a local sound. For continuous music, use `film.audio.push({ src: 'score.wav', bus: 'music' })`. Set `mix` on `direct` for track gains, ducking and loudness. See [media](media.md) for audio fields, built-in effects, masks and blends.

## Inspect the compiled film

`film.toJSON()` and `JSON.stringify(film)` emit version 1 with `width`, `height`, `fps`, ordered `scenes` and optional `audio` and `mix`. Each scene has a `name`, an independent `stage` and optional `marks` mapping names to local frame indices. Camera and plane tracks use scalar constants or one value per frame. A click records its plane's name in `target`. The compiled JSON preserves the picture and schedule. Keep the source script for new timings, layouts and camera treatments.
