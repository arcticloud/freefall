# Companions

The companion is the little character Heffy draws next to the pointer. Each
one is a data file in this folder (`paper-plane.json`, `paper-arrow.json`);
`build.rs` embeds every `*.json` here except `mark.json`, so adding a
companion means adding a file. Nothing is loaded from disk at run time, and
nothing a web page or the model sends can load a drawing.

The overlay draws the companion with Direct2D as vector shapes at the
monitor's real DPI, and the Settings page and the onboarding draw the same
shapes as SVG. The app icon, the tray icons and the installer icon come from
`mark.json`.

## What an artist delivers

One folder per character, `art/<id>/`, with:

```
art/<id>/companion.json        name, size, motion (below)
art/<id>/full/<state>.svg       the drawing for 64 px and larger (picker, previews)
art/<id>/small/<state>.svg      the cursor-size drawing (24 to 60 px)
```

States, one SVG each in both `full/` and `small/`:

| file | when the overlay shows it |
|---|---|
| `idle.svg` | nothing is happening |
| `idle_wake.svg` (optional) | idle with the wake word on: it is listening for its name |
| `listening.svg` | the user is talking |
| `thinking.svg` | the model is thinking |
| `acting.svg` | Heffy is clicking and typing |
| `asking.svg` | Heffy waits for the user's answer |
| `done.svg` | the task is finished |
| `error.svg` | something failed |
| `stopped.svg` | the user stopped it, or Heffy is paused |

Every SVG:

- Canvas exactly **352 x 256** (`viewBox="0 0 352 256"`).
- The **hotspot at (34, 34)** in every state: the point the companion
  points with (the plane's nose). The overlay puts this point on the
  spot Heffy clicks, so it must not move between states. Keep the character
  below and right of it; an arrow's barb may stick out a little to the left.
- Top-level groups `<g id="...">` are the layers, drawn in this order:
  - `keyline`: a light rim around the body (paper `#FBF8F2`). Drawn on the
    desktop and on dark backgrounds so the ink outline does not vanish on a
    dark window. In `small/` make it about 9 units wider than the ink edge
    (one pixel at cursor size); in `full/` about 3 units.
  - `body`: the character, with its ink outline.
  - `eyes`, `mouth`: the face, separate so they can blink and move.
  - `prop-1`, `prop-2`, ...: the state's prop (sound arcs, thought dots, a
    badge), each piece its own layer so it can move on its own. Give a prop
    with an ink outline its own paper rim inside the same layer; the arcs and
    strips in light cobalt need none.
- Allowed inside a layer: `path`, `rect`, `circle`, `ellipse`, `line`,
  `polyline`, `polygon`, nested `g`; `translate`, `rotate`, uniform `scale`
  and `matrix` transforms; `fill`, `stroke`, `stroke-width`,
  `stroke-linecap`, `stroke-linejoin`, `opacity`; a clip path made of one
  circle, ellipse or rect. **No** text, images, gradients, filters, masks or
  CSS. Flat colours only, from the palette in the art direction (cobalt
  outside, paper inside, a blue-black ink outline, pollen waiting, mint done,
  berry error, slate stopped; never orange).
- At most 400 shapes per state.

The `small/` drawing is not the full one shrunk: it is redrawn for 24 to 60
pixels. Bigger eyes (each eye at least 3 px tall at 28 px), no thin creases,
a heavier outline, fewer and bigger prop pieces (two sound arcs, not three).
Check it at real pixels before handing it over.

### companion.json

```json
{
  "id": "paper-plane",
  "name": "Paper plane",
  "blurb": "A folded paper plane. Its sharp nose is where it clicks.",
  "size": 30,
  "small_below": 72,
  "max_tilt": 70,
  "trail": "#7B93FF",
  "states": {
    "idle": { "layers": { "eyes": [{"ch": "sy", "keys": [[0, 1], [0.07, 0.1], [0.15, 1]], "every": [3, 6]}] } },
    "thinking": { "motion": [{"ch": "x", "wave": [14, 1.8, 0]}, {"ch": "y", "wave": [10, 1.8, 0.25]}] }
  }
}
```

- `id`: lowercase letters, digits and dashes; the file name of the asset.
- `name`, `blurb`: shown in the picker. One plain sentence for the blurb.
- `size`: the drawing's length on screen in points at 100 % (the plane is 30).
- `small_below`: below this many pixels the overlay uses `small/`.
- `max_tilt`: how far, in degrees, it leans into the direction it flies.
- `trail`: the colour of the streamer it leaves in flight.
- `states.<state>.motion`: tracks that move the whole figure.
- `states.<state>.layers.<layer>`: tracks that move one layer around its centre.

A track is `{"ch": channel, <source>, options}`:

- Channels: `x`, `y` (units of the canvas), `fwd` (along the direction it
  points), `rot` (degrees), `scale`, `sx`, `sy`, `opacity`.
- Sources, one per track:
  - `"wave": [amplitude, period s, phase 0..1]`: a sine. On `scale`, `sx`,
    `sy` and `opacity` it multiplies (1 + amplitude * sin).
  - `"keys": [[t, value], ...]`: keyframes in seconds from the start of the
    state. Plays once unless `"loop": true`; with `"every": [min, max]` it
    plays again after a random pause (blinks). `"ease"`: `smooth` (default),
    `linear`, `out`, `in`. `"delay"`: seconds before it starts.
  - `"mic": [base, gain]`: follows the microphone level (listening only).
- At most 16 tracks per layer.

Motion rules from the art direction: idle stays still apart from a blink
every 3 to 6 seconds (a still companion costs no CPU); landing overshoots by
3 to 4 degrees and settles; nothing jitters.

## Building the asset

```
cd clients/windows-app/companions
PYTHONUTF8=1 python tools/svg2companion.py art/<id> <id>.json
```

The tool (standard library only) checks everything above and writes the JSON
the app embeds. Then render every state at 1x, 2x and 4x on light and dark,
with the overlay's own renderer, and look at it:

```
cargo build -p freefall-app
heffy --companion-sheet C:\some\folder
```

It writes one PNG per state, size and background, motion frames, the
picker-size drawing, the app mark at 16 to 256 px, and whole overlay scenes
(`scene_*.png`: flight with its trail and label, listening, thinking, a
bubble, a confirmation, landing). No window opens.

The built-in characters are drawn by `src/make.py` (small 3D paper models
flat-shaded into SVG), which writes `art/*/full|small/*.svg` and
`art/mark/*.svg`; the mark goes through `--mark`:

```
PYTHONUTF8=1 python src/make.py
PYTHONUTF8=1 python tools/svg2companion.py --mark art/mark mark.json
```

## Dropping in an art set (manifest.json)

The design track delivers whole sets in the site's mascot layout: a folder
with `manifest.json` (per character: `key`, `name`, `canvas` 352 x 256, `tip`,
`centre`, `body_width`, and per state `svg`, `svg_dark`, `svg_small`,
`svg_small_dark`, paths relative to the manifest) and the SVGs it names. The
SVGs may be traced (VTracer and the like): any `viewBox`, no layers, curves in
many small pieces. The tool takes such a set as it is:

```
cd clients/windows-app/companions
PYTHONUTF8=1 python tools/svg2companion.py --set C:\path\to\set\manifest.json paper-plane paper-plane.json --art art/paper-plane
PYTHONUTF8=1 python tools/svg2companion.py --set C:\path\to\set\manifest.json paper-crane paper-crane.json --art art/paper-crane
PYTHONUTF8=1 python tools/svg2companion.py --set C:\path\to\set\manifest.json paper-arrow paper-arrow.json --art art/paper-arrow
PYTHONUTF8=1 python tools/svg2companion.py --set C:\path\to\set\manifest.json paw-cat paw-cat.json --art art/paw-cat
PYTHONUTF8=1 python tools/svg2companion.py --set C:\path\to\set\manifest.json paw-dog paw-dog.json --art art/paw-dog
PYTHONUTF8=1 python tools/svg2companion.py --set C:\path\to\set\manifest.json paw-gecko paw-gecko.json --art art/paw-gecko
PYTHONUTF8=1 python tools/svg2companion.py --set C:\path\to\set\manifest.json hedgehog hedgehog.json --art art/hedgehog
PYTHONUTF8=1 python tools/svg2companion.py --set C:\path\to\set\manifest.json robot-pincer robot-pincer.json --art art/robot-pincer
PYTHONUTF8=1 python tools/svg2companion.py --set C:\path\to\set\manifest.json robot-glove robot-glove.json --art art/robot-glove
PYTHONUTF8=1 python tools/svg2companion.py --set-mark C:\path\to\set\manifest.json paper-plane mark.json
PYTHONUTF8=1 python tools/svg2companion.py --set-poses C:\path\to\set\manifest.json paper-plane poses/paper-plane.json wave-hello celebrate sleeping fly-arc
```

- The set's states map to the app's: `idle` to `idle`, `wake` to
  `idle_wake`, `working` to `acting`, `waiting` to `asking`; the others keep
  their names. `idle` through `stopped` are required, `wake` is optional.
- The drawings, tip and centre come from the set; the name, blurb, size and
  motion from `art/<key>/companion.json` (`--art`). Without one a character
  gets the set's name and only the overlay's own flight tilt, so for a new
  character copy the plane's `companion.json` into `art/<key>/` and change
  the name and blurb.
- The overlay and the picker use the `-dark` drawings (they carry the paper
  keyline the desktop needs); `--light` takes the plain ones instead.
- A traced drawing is one `body` layer: the figure keeps its motion (tilt,
  circling, landing), but eyes cannot blink and props cannot move on their
  own. The tool lists the motion it leaves out. To get them back, give the
  SVG top-level `<g id="eyes">`, `<g id="prop-1">` ... groups; the tool then
  uses them.
- Traced curves are written as polylines, within 0.2 canvas unit for the
  full drawing and 0.4 for the cursor-size one. That is about a third of a
  pixel at the largest size each is drawn: the full drawing at most about
  1.7 px per unit (the big preview in Settings on a 200 % display), the
  cursor-size one below 72 px, about 0.3 px per unit.
- Heffy has no violet anywhere. `cargo test`
  (`no_companion_and_not_the_mark_draws_violet`) checks every colour of
  every companion, the poses and the mark (violet or lavender: hue 236 to
  300 degrees, coloured, neither ink nor paper). The final cobalt set
  (`C:\ft-site\r3\mascot\manifest.json`, accent cobalt, 17.12.2026) draws
  thinking in sky cyan and passes as it is. For a set that still has violet
  somewhere, `--no-violet OTHER_SET` takes such a state from another set
  with the same drawing in the same place (within 2 units, so the tip does
  not move); thinking without one keeps the idle drawing, any other violet
  state is refused. Nothing is ever recoloured.
- `--set-poses` writes the plane's poses the pages use (`poses/`, a 600 x
  400 canvas): a wave on the welcome screen, celebrate on the last word of
  the setup, fly-arc while a speech model downloads and sleeping on the
  panel when no brain is connected. Each is one traced drawing with its
  bounds, so the page frames the figure; a pose shows only while the plane
  is the companion.
- The pages carry the list of companions (name, blurb, sizes) in their HTML
  and get the drawings over the bridge: the page asks `ui_companion` with a
  built-in id (or `ui_pose` with a pose name) and the shell posts that
  companion's states (or the pose) back. A traced
  character takes 410 to 710 KB and WebView2 loads about 1.4 MB of page, so
  the drawings stay out of it, and a page can only name a built-in
  companion, never hand the app a drawing. `cargo test`
  (`every_page_fits_what_webview2_can_load`,
  `every_built_in_companion_reaches_the_pages_over_the_bridge`) checks both.

Then look before you ship, through the app's own renderer, without replacing
anything:

```
heffy --companion-sheet C:\some\folder paper-plane.json paper-arrow.json mark.json
```

When the pictures are right, copy the JSON files over the ones in this
folder, run `cargo test -p freefall-app` (it checks every state, the tip, the
mark's corner for the listening dot and the page size) and commit. Nothing
else changes: `build.rs` embeds the files, and the overlay, the pages and the
icons draw from them.
