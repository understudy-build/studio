# Edit a film with an agent

Start with a scene name and the action to change. In the mail example, “hold for half a second before pressing Send” means moving `send.press` from 3 to 3.5 seconds. At 30 fps the viewer gets 15 more frames. The camera, cursor, effect and receipt all follow the mark.

```sh
studio doctor --json
studio init mail
cd mail
studio inspect technical.ts --json
studio review technical.ts --strict -o original.png
studio variants technical.ts --scene send --mark press -o cameras.png
studio diff technical.ts --retime send.press=3.5 -o revision.png --json
studio explain technical.ts --mark press --retime send.press=3.5 --json
studio export technical.ts --mark press --retime send.press=3.5 -o pressed.png
studio pack technical.ts --retime send.press=3.5 -o approved
studio verify approved
studio draft approved/film.json -o draft.mp4
studio export approved/film.json --strict -o send.mp4 --json
studio qc send.mp4 --film approved/film.json --json
```

Open the images and play the result with audio. A file can pass frame count, frame rate and luminance checks while a pointer clicks an invisible control. The [reviewer](vision.md) checks those interactions before export. It cannot judge the contents of the control, the pacing or the artistic fit of the score.

## Choose a source

- Use [TypeScript](director.md) to relate camera moves, subjects, cues, layout and sound. A script default-exports a film or a function that receives `{ variant, aspect }` and returns one. The CLI runs it with Node 24, including on inspect, diff and review. Use trusted code. Keep logs off stdout in machine-readable runs.
- Use [custom engines](engines.md) to embed native WGSL fragment/compute shaders (`shader()`), plug in external WebGL/WebGPU/native frame producers (`producer()`), or stream linear HDR + CoC frames directly into `studio pipe`.
- Use [ingest](ingest.md) for recordings, screenshots, image sequences or a local delivery from another tool. An imported film keeps the original media and an editable cut. Use [media edits](media.md) for trims, speed, masks, blends, music and narration.
- Use [film JSON](../examples/demo/film.schema.json) to hand off a resolved cut. The editor schema lives beside the stage schema after `init`. The top level defines version 1, dimensions, fps and ordered scenes. Each scene has a unique name, a stage with matching or inherited dimensions and frame rate, and optional marks in local frames. Supply filenames relative to the project. Studio uses a width divisible by 8 and an even height for MP4.
- Keep a native stage for a single scene, live motion overrides or terminal watch mode. Use a hardware shot list for a physical device. These workflows can run without Node.

A minimal film needs no artwork. Save this beside the schemas as `card.json` and run `studio export card.json --strict -o card.mp4`.

```json
{
  "$schema": "./film.schema.json",
  "version": 1,
  "width": 1280,
  "height": 720,
  "fps": 30,
  "scenes": [{
    "name": "opening",
    "marks": { "arrival": 12 },
    "stage": {
      "duration_sec": 2,
      "background": "#11121a",
      "camera": { "target": [0,0,0], "distance": 5, "elevation_deg": 0 },
      "surfaces": [{
        "name": "card", "size": [2,1.3], "position": [0,0,0],
        "rotation_deg": [0, [[0,-45],[0.4,0]], 0],
        "color": "#ed684c", "corner_radius": 0.12
      }],
      "audio": [{ "src": "sfx:note:A3", "at": 0.4 }]
    }
  }]
}
```

## Read the evidence

Frame intervals include their start and exclude their end. Frame numbers are absolute unless you select a scene. With `--scene`, frame numbers start at zero there. A mark must resolve to one scene. `explain` reports the local frame, absolute frame, evaluated camera, geometry, overlays, local sound and global score. Gains precede bus mixing.

`review` checks all selected scenes. A small sheet prioritizes scenes with issues. Each scene uses its own clock in the captions. Pass `--cue 10,20` to prioritize specific local frames or `--report-only` for JSON without a sheet. A film's named marks automatically join those candidates. `--strict` sets a failing exit status after writing the evidence. Use the diagnostic's scene, frame and stage path to find the bad event.

`diff` compares two files, or a file and an override. It resolves asset content before comparing fields, reports moved marks and separates global mix changes. Sheets compare up to eight frame pairs. A time shift shows both the old and new cue times when space permits. A scene that only moved down the timeline appears in the report without duplicating an unchanged picture.

`variants` compares wide, macro and orbit treatments. The director recomputes framing and click positions. A resolved JSON file has only baked geometry. Its comparisons adjust camera distance or angle and leave overlays in screen space. Recompose the source to keep subject tracking.

## Render and share

`--retime scene.mark=seconds` is repeatable. `--aspect portrait`, `square` and `landscape` recompose at 1080 × 1920, 1080 × 1080 and 1920 × 1080. `--variant name` selects a branch in a default-exported function. Each override applies to one command. Save lasting changes in TypeScript or pack a cut with those overrides.

```sh
studio draft kinetic.ts --scene resolution -o idea.mp4
studio export kinetic.ts --from 72 --to 100 -o join.mp4
studio export kinetic.ts --aspect portrait --preset social -o vertical.mp4 --strict
studio sound vertical.mp4 --json
```

Draft uses a fast encode and scales down to an encoder-compatible size when possible. Export uses full dimensions. The x264 CRF is 16 by default, 14 for `master`, 19 for `social` and 21 for `share`. The presets control compression. Choose an aspect separately. An excerpt renders the requested frames on the original scene clock. A draft can also trim a cached scene. A full-resolution export always uses the source or a matching export. Global audio follows the offset. Scene cues stop at the cut.

Studio stores scene encodes, stills, comparison frames, soundtracks and media intermediates in `.studio/` beside the source. Set `STUDIO_CACHE` to use another directory. Each job hashes the source files and verifies cached bytes before reuse. Changing a bus gain reuses the scene encodes. Changing the camera reuses the mix when the timing stays fixed. Strict checks run even on a cache hit. [Measure a revision](performance.md) with two release builds or remove the cache between runs to reclaim disk space.

`--strict` checks selected scenes before rendering and verifies encoded video and the presence of expected audio before replacing an MP4. A strict still checks the chosen scene. Run `qc --film` with the exact cut used for a full export. It checks frame size, timing and planned cuts, then measures sound. Expected sound must be present and end within 100 ms of the picture. It does not compare the video to a reference pixel by pixel.

`pack` creates a fresh folder containing `film.json`, local media and a SHA-256 manifest. `verify` checks file contents and referenced asset membership against that manifest. It cannot establish authorship. Keep the TypeScript for responsive edits. Include local font files in the film when typography must match on another machine. System fonts and encoders can vary.

## Bring in a product model

Run `studio export dial.ts --strict -o dial.mp4`. The [example](../author/dial.ts) builds a lathed, knurled dial and sends its OBJ data through the same importer as a file. To use your own, place this inside a director scene with `screen`, `camera` and `hold`.

```ts
const part = screen('Case', {
  src: 'case.obj', size: [4, 4],
  model: {
    yaw: [-38, 22], pitch: 16, resolution: 1024,
    materials: { shell: { color: '#cfcbc3', metallic: 0.8, roughness: 0.32 } },
  },
})
camera.frame(part)
hold(3)
```

The CPU renderer fits the mesh to a unit sphere, interpolates angles in degrees and depth-tests triangles. A still needs only the requested angle. Movies cache transparent FFV1 frames, including just the selected interval for an excerpt. A media edit or a source offset can require the complete turntable. Use square plane dimensions. It accepts vertices, normals, triangles, convex polygons, negative indices and named materials. Texture maps, external MTL files, rigging and intersections with other stage objects are outside this renderer. The stage sees a single plane. Limit meshes to 24 MiB and 250,000 triangles, and choose a resolution from 64 to 2048. Long or complex shots also have a work limit.

## Automate the edit

`studio capabilities --json` lists commands, flags, treatments and effects. `studio doctor --json` reports native and project readiness separately. Check the `projects` field before launching a film job. The default CLI binary embeds the runtime and starter files. No package install is required after building.

Use `--json` for versioned project reports. Export and draft write one JSON object per line. Each `scene` event gives the name, original frame count, cache status and key. For a partial scene, `range.from` and `range.to` give the inclusive start and exclusive end on the scene clock. The final `done` gives the output path and delivered frame count. Look for `score_cached` on movies with audio, `cached` on stills and `qc` on strict movie exports. A failed operation returns nonzero. Read stderr for an `error` with a code, message and any diagnostic paths or choices. A failing strict review still writes its report to stdout.

For clients without a shell, launch `studio mcp --root /absolute/project` over standard input and output. Choose a directory of trusted local assets. By default film tools accept JSON and block external producers. Add `--allow-scripts` only for code and producers you trust to run with your user permissions. The root check limits direct file arguments and local asset paths. It does not sandbox scripts, producers or media decoders.

- `studio_inspect`, `studio_explain`, `studio_review`, `studio_frame`, `studio_variants` and `studio_diff` return structured evidence. Image tools also return an inline PNG bounded to 1600 pixels per side. A review defaults to six frames and accepts up to 16.
- `studio_beats` and `studio_sound` analyze a local recording.
- `studio_ingest`, `studio_draft`, `studio_export` and `studio_pack` create new directories under the root. The client cannot choose an overwrite path. An export uses strict review and QC.

Call `tools/list` for argument schemas. For example, pass `{"path":"technical.ts","mark":"press","retime":"send.press=3.5"}` to `studio_explain` in a trusted script session. The stdio server supports [session initialization](https://modelcontextprotocol.io/specification/2025-11-25/basic/lifecycle) and [server discovery](https://modelcontextprotocol.io/specification/2026-07-28/server/discover).
