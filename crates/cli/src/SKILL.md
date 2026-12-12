---
name: studio
description: Render and review software films from screenshots, recordings and timed camera moves with the Studio CLI.
---

Use a stage for cards, titles, wipes, cursor interaction and timed audio. Use a shot list for close-ups of a display with physical focus and reflections.

1. For a new stage run `studio init film`. Replace the starter SVG with a screenshot or recording, preserving its aspect ratio in the surface size. Resolve asset paths relative to the JSON file.
2. Run `studio inspect film/stage.json --json`. Fix missing files and check frame rate, duration and dimensions. Frame indices start at zero. Stage keys and click times use seconds.
3. Render a contact sheet with `studio stage film/stage.json --at 0,1,2.8,3.2 --contact-sheet sheet.png`. Choose times around actual transitions. Inspect framing, type, contrast and the cursor target.
4. Check a single frame with `studio stage film/stage.json --frame 84 -o still.png` or a range with `--from 60 --to 105 -o excerpt.mp4`. The end is exclusive.
5. Export with `studio stage film/stage.json --json -o film.mp4`. Run `studio qc film.mp4 --stage film/stage.json`. Check any reported jump against the intended action before delivering the output.

For scripted camera moves, run `cd film && node showcase.ts > showcase.json` with Node 24, then inspect the generated JSON. The local `studio.ts` supports sampled tracks, springs, loops, staggered starts and click sounds. Regenerate the JSON after each edit. Use `studio stage showcase.json --watch --frame 84` from that directory to keep the preview open. Enter a frame number, percentage, `+`, `-` or `q` on stdin.

For a hardware film use `studio validate shots.json`, `studio preview shots.json --page page.png -o sheet.png`, `studio render shots.json --page page.png -o film.mp4`, then `studio qc film.mp4 --shots shots.json`. Use `studio devices` for viewport dimensions. Preserve legibility at delivery size.
