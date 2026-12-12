# Turn a capture into an editable film

`studio ingest` copies local pictures and sound into a new folder and writes `film.json`. The film uses relative paths. Move the entire folder, then review, cut or export it without the original files. Ingest requires Node 24 and ffprobe.

```sh
studio ingest take.mp4 --out opening --json
studio explain opening/film.json --frame 0 --json
studio review opening/film.json --out contact.png
studio export opening/film.json --out film.mp4
```

Choose a new output directory. Ingest leaves an existing directory alone. The result includes the absolute film path, dimensions, frame rate, copied asset paths and per-scene frame counts.

- A PNG or JPEG becomes a three-second still.
- A directory of numbered PNG or JPEG frames, or a quoted pattern like `'render/frame_%04d.png'`, becomes a sequence in natural order. The default is 24 fps.
- MP4, MOV, M4V, WebM, MKV, AVI and GIF use the probed video duration. Video sound travels with the picture. Bake any display rotation into the source first.

The first input sets the output dimensions, rounded up to a width divisible by 8 and an even height, both at least 64 pixels. When the first input is video, its nearest whole frame rate sets the timeline. Use a manifest to override these defaults.

## Frame a control on a high-density screen

Save a screenshot of the visible browser viewport as `inbox.png`. Save this manifest beside it as `capture.json`. A 2880 × 1800 screenshot from a 1440 × 900 CSS viewport puts the send button at pixel (2280, 1440).

```json
{
  "version": 1,
  "width": 1920,
  "height": 1080,
  "fps": 30,
  "clips": [
    { "name": "Inbox", "src": "inbox.png", "duration_sec": 1 },
    {
      "name": "Send",
      "src": "inbox.png",
      "viewport": { "width": 1440, "height": 900 },
      "regions": { "send": { "x": 1140, "y": 720, "width": 180, "height": 60 } },
      "focus": "send"
    }
  ]
}
```

```sh
studio ingest capture.json --out demo --json
studio export demo/film.json --scene Send --frame 0 --out send.png
```

The two scenes share one copied screenshot. The second camera frames the whole button and keeps the view inside the picture where possible. The source stays full resolution. The scene's `capture.regions` retains all named boxes in source pixels for subsequent edits.

To collect the geometry in your own browser, evaluate this expression in the same viewport and scroll position as the screenshot. Replace the selector with one from your page. The result supplies `viewport`, `regions` and `focus` for one clip.

```js
({
  viewport: { width: innerWidth, height: innerHeight },
  regions: { send: document.querySelector('[data-action="send"]').getBoundingClientRect().toJSON() },
  focus: 'send',
})
```

Omit `viewport` for source-pixel coordinates. Every rectangle must fit inside the capture. For a full-page screenshot, use the page dimensions and add the scroll offsets to the viewport coordinates.

## Assemble generator takes

Save the generated videos locally beside a version 1 manifest. Each array entry becomes a scene, in order. Relative paths must stay inside the manifest's folder. Give repeated sources distinct names.

```json
{
  "version": 1,
  "fps": 24,
  "clips": [
    { "name": "Shore", "src": "wave.mov", "start_sec": 0.5, "duration_sec": 2 },
    { "name": "Flight", "src": "birds.mp4", "muted": true }
  ]
}
```

`start_sec` trims picture and sound together. If you omit `duration_sec`, the clip runs through the remaining footage. Durations round to the nearest whole frame with a minimum of one frame. A longer duration holds the last picture after playback ends. The renderer fits each uncropped picture within the output without stretching it. Studio reads local files only. It needs no provider credentials.
