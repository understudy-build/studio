---
name: studio
description: Direct, revise, render and verify local films from footage, software captures, artwork, 3D models and sound with Studio.
---

Start with the intended change in the viewer's understanding. Choose a subject and an action for each scene. Name the instant the viewer needs to see, then attach the camera, subject, sound and response to that cue.

1. Check `studio doctor --json` and `studio capabilities --json`. A film project needs Node 24, FFmpeg and ffprobe. A native stage can run without Node. Only run trusted TypeScript or JavaScript. Even inspection executes the module.
2. Run `studio init film` for editable examples and types. Use `technical.ts` for a software interaction, `kinetic.ts` for type and motion, or `dial.ts` for a product turntable. For local footage or a browser capture manifest use `studio ingest take.mp4 -o cut` and edit `cut/film.json`. Paths resolve relative to the project file.
3. Run `studio inspect film/technical.ts --json` for names and frame ranges. Times use seconds. Marks are zero-based scene frames. A range includes its start and excludes its end. Check a moment with `studio explain film/technical.ts --mark press --json` or `studio export film/technical.ts --mark press -o press.png`.
4. Run `studio review film/technical.ts --strict -o sheet.png --json`. Read the diagnostics and inspect the PNG. Check type size, framing, continuity and whether the viewer can follow the action. An interaction check uses geometry. Inspect the pixels to confirm what a target actually shows.
5. Try `studio variants film/technical.ts --mark press -o cameras.png`. Compare a proposed edit with `studio diff film/technical.ts --retime send.press=3.5 -o change.png --json`. Keep an approved timing in the script or repeat the override when rendering. Use `studio draft film/technical.ts --aspect portrait -o draft.mp4` to see the motion. Recompose for each delivery size.
6. Run `studio export film/technical.ts --strict -o final.mp4 --json`. Check the final event, play the result with sound and inspect any outliers. Use `studio sound final.mp4 --json` and `studio qc final.mp4 --film film/technical.ts --json` to check a delivered movie against its source.
7. Save the editable source and its local inputs. Use `studio pack film/technical.ts -o release` and `studio verify release` for a portable cut. The pack preserves resolved stages and assets. Reopen the TypeScript for responsive camera and timing edits.

For a single stage, run `studio review stage.json -o sheet.png` then `studio stage stage.json --watch --frame 84`. Enter a frame number, percentage, `+`, `-` or `q`. Render a range with `studio stage stage.json --from 60 --to 105 -o excerpt.mp4`. Check a full export with `studio qc movie.mp4 --stage stage.json`.

For a physical display with focus and reflections use `studio devices`, `studio validate shots.json`, `studio preview shots.json --page page.png -o sheet.png`, `studio render shots.json --page page.png -o movie.mp4`, then `studio qc movie.mp4 --shots shots.json`.

For bespoke simulations or shaders, use `shader('pass.wgsl', { params, compute })` for native WGSL fragment/compute passes on Studio's GPU, `producer('Sim', { src, resolution, pixelFormat, dof, params })` to drive an external engine with Studio's camera and `STUDIO_REQUEST`/`STUDIO_REGIONS`, or `studio pipe --pixel-format rgba16f --dof` (with stdin or `--input-raw`) for direct HDR optical finish and encoding. On Unix a per-binary warm GPU/Node daemon keeps repeated commands under 50 ms; inspect or stop it with `studio daemon status|stop`, or bypass it with `STUDIO_NO_DAEMON=1`.
