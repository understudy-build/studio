# Cut footage and mix sound

Run `sh examples/stories.sh` from the repository root. The script builds Studio, generates the inputs locally and exports two 1280 × 720 films at 30 fps under `target/stories/`. Use Node 24, FFmpeg with libx264, ffprobe and a working Studio build environment. Set `STUDIO_BIN` to reuse a built executable.

| Source | Output | What to edit |
| --- | --- | --- |
| [narrated.ts](../author/narrated.ts) | `narrated.mp4`, 10 s | Move the Moon across a procedural Sun. Each voice cue anchors both narration and captions. The music ducks under speech. |
| [documentary.ts](../author/documentary.ts) | `documentary.mp4`, 11 s | Cut a generated sunset into three shots. Slow the close-up and its surf to 75% while the score continues across cuts. |

The examples generate their own artwork and music. For local previews, the script reads the two lines in `dialogue` using the macOS Samantha voice or `espeak-ng` on other systems. To use your own recordings, run `sh examples/stories.sh line1.wav line2.wav`. Aim for 3.18 and 3.7 seconds respectively. The script shortens longer takes by up to 1.35× and rejects longer recordings. Keep generated voices local and use narration you can distribute for a release.

## Try a second cut

Once the inputs exist, edit and export the TypeScript directly. The commands below assume `studio` is on your path. You can also use `target/debug/studio`.

```sh
studio export author/documentary.ts --retime ripples.line=0.6 -o target/stories/late.mp4 --json
studio export author/narrated.ts --scene totality -o target/stories/totality.mp4
studio export author/narrated.ts --aspect portrait --frame 58 -o target/stories/portrait.png
studio sound target/stories/narrated.mp4 --json
studio beats target/stories/tides.wav --json
```

In the first export, check that the `horizon` and `reflection` scene events report `"cached":true` when their inputs and renderer are unchanged. The second export takes its score from the five-second mark of the full film. Scene-local cues still start on the scene clock. Studio mixes the selected scenes while it renders their pictures. It keeps the mastered AAC track for the next export. Changing a bus gain, a cue or an audio file starts a fresh mix and leaves picture caches intact. For an excerpt, Studio applies fades, ducking and normalization across the intersecting scenes before cutting the audio at the requested frame boundaries.

## Place a clip

```ts
import { direct } from './director.ts'

const film = direct({ fps: 30, mix: { music: 0.65, duck_db: 9, lufs: -17 } })
film.audio.push({ src: 'score.wav', bus: 'music', loop: true })
film.scene('water', ({ clip, camera, mark, sound }) => {
  const shot = clip('shore', {
    src: 'coast.mp4', in: 4, out: 7, speed: 0.75,
    sound: { bus: 'effects', volume: 0.6 },
  })
  camera.frame(shot)
  sound('line.wav', { after: mark('line', { at: 0.35 }), bus: 'voice' })
})
export default film
```

Paths resolve against the project file. The clip starts with the scene. The source interval includes `in` and excludes `out`. Its duration on screen is `(out - in) / speed`, four seconds here. Omit `sound` for silent picture. Studio changes audio tempo while preserving pitch. Speed ranges from 0.125 to 8. The renderer holds the last video frame if a scene outlasts its footage.

Use `mask: 'matte.png'` to multiply alpha by luminance. White keeps the picture and black reveals the background. Use `blend: { src: 'light.mov', mode: 'screen', opacity: 0.3 }` for a second layer. The modes are `normal`, `screen`, `multiply`, `overlay` and `addition`. Normal mode uses the second layer’s alpha. The RGB modes preserve the base alpha. Studio scales layers to match the source, plays them from their first frame at normal speed and holds their last frame. It applies the mask after the blend.

In a film JSON scene, place `edit: { in_sec: 4, out_sec: 7, speed: 0.75 }` on a texture or an overlay layer. Put `mask` and `blend` inside `edit`. Use either `in_sec` or an existing texture’s `start_sec` for the trim. Put sound in `stage.audio` separately. The project runtime caches lossless FFV1 edits by input content and settings. Allow disk space for the uncompressed color detail of each distinct edit.

## Mix and inspect

Use `film.audio` for cues that span cuts and `stage.audio` for cues bounded by their scene. For either list, `at` is the start on that clock, `start_sec` skips source time, and `duration_sec` sets the maximum playback time after retiming. All times are seconds. `loop` repeats the source. `fade_in_sec` and `fade_out_sec` run on the playback clock. A fade-out needs an explicit duration. Use `sfx:click`, `sfx:shutter`, `sfx:chime` or `sfx:whoosh` as a source to synthesize a cue locally. Use `sound('sfx:note:F#3', { at: 1.2, bus: 'music' })` for a pitched mallet with a two-second decay. Notes accept A through G, an optional sharp and octave 1 through 7 at A4 = 440 Hz. The [kinetic example](../author/kinetic.ts) attaches each note to a bar entrance.

Clip `volume` and the `music`, `voice` and `effects` gains in `mix` are linear, with 1 as unity. Unassigned clips go to `effects`. A positive `duck_db` caps how far speech can lower music. Set `lufs` for one-pass EBU loudness normalization with a −2 dB true peak target. Both features default to off. The final mix is stereo AAC at 48 kHz. A film without cues has no audio stream.

`studio sound` measures the encoded track. Check `integrated_lufs`, `true_peak_dbfs` and `loudness_range_lu` after normalization. `silence` lists spans below −50 dB lasting at least 150 ms. `sub90_db` and `above90_db` are RMS levels after low-pass and high-pass filtering at 90 Hz. Non-finite measurements become `null`. A silent video returns `has_audio: false`.

`studio beats` finds transient onsets in 10 ms windows for tracks up to one hour. Its `beats` array contains seconds. Treat these as candidate edit points. `bpm` is an estimate based on repeated intervals and stays `null` when there is too little evidence.
