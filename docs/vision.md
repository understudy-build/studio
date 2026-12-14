# Review before export

Run `studio review stage.json --report-only --json` after changing timing. It checks every click even when the sheet has room for only one frame. Use `--strict` to return a failing exit status after writing the report and any requested sheet.

```sh
studio review stage.json --limit 12 --out review/sheet.png --strict --json
studio explain stage.json --frame 600 --json
```

Both commands accept the same `--motion path.ndjson` camera and surface overrides as the renderer. Stage frame numbers start at zero. Pass a film to select a named `--scene`, or use `studio explain film.json --mark send --json` to find a named cue.

## Tell Studio what a click means

Set a click's optional `target` to a unique surface name. The hotspot uses output pixels from the top left. The following cursor clicks the middle of a 1920 × 1080 stage at ten seconds.

```json
{
  "type": "cursor",
  "x": 960,
  "y": 540,
  "clicks": [{ "at": 10, "target": "Article card" }]
}
```

A click without a target still checks the cursor's size, opacity, scale, timing and hotspot. With a target, Studio traces a ray from the evaluated camera through the hotspot. It checks the rotated surface, rounded corners, depth, camera clipping and opaque screen rectangles. It reports missing or ambiguous names separately.

For example, moving a click to 10 seconds on a 60 fps timeline after its cursor has faded produces this diagnostic.

```json
{
  "code": "click_cursor_invisible",
  "frame": 600,
  "last_visible_frame": 590,
  "path": "/overlay/0/clicks/0",
  "message": "The cursor is hidden at the click. Move its exit after the interaction."
}
```

The path is a JSON Pointer into the stage. Studio looks back up to ten seconds on the opacity track for the most recent visible frame. Run `explain` on both frames, edit the exit or click time and run the same review again.

## Choose evidence

The version 1 stage report includes `passed`, `diagnostics`, `fps`, `total_frames`, the chosen `frames` and their `samples` with labels and timestamps. The `output` field defaults to `review/sheet.png` beside the stage. With `--report-only` it is null and no GPU is needed. Both modes load the stage assets. Install ffprobe for audio checks.

The sheet budget defaults to 16 frames and accepts 1–64. Issues, clicks, cuts and endpoints get priority. Studio fills gaps with camera extremes, surface changes, settled titles, texture switches, wipe midpoints and audio starts. Motion estimates use up to 4096 time samples. Diagnostics always run at full stage resolution, while contact-sheet tiles render directly at native tile size (up to 480 × 608) to keep visual reviews fast. Declare planned hard cuts on the stage with `"cuts": [48, 96]`. Each number is the first frame after a cut. Entries must increase and stay inside the stage, after frame zero.

## Read the frame

`explain` returns the evaluated camera and surfaces in draw order. Bounds use pixel edges `[left, top, right, bottom]`. The field `visible_bounds` clips the projection to the camera and viewport. `visible` means the geometry intersects the frame with positive opacity. `center_occluded_by` checks the midpoint of the visible bounds against opaque surfaces. Review tests the actual click point separately. Geometry checks cannot infer content within texture pixels or arbitrary overlay artwork.

Overlay entries include up to 64 sprite bounds and their total count. Review tests text ink at rest, after the last word rises. Active audio entries describe scheduled gains and source trims before mixing. Missing, unreadable and empty audio clips produce diagnostics. When an external [producer](engines.md#external-frame-producer-producer) writes normalized bounds to `STUDIO_REGIONS`, `explain` surfaces them under `producer_regions`. Use rendered frames and audio QC to judge appearance and sound.
