<p align="center">
  <img src="docs/screenshots/icon-gnome.png" width="120" alt="Comfy-GNOME icon">
</p>

<h1 align="center">Comfy-GNOME</h1>

<p align="center">A native GTK4 / libadwaita frontend for <a href="https://github.com/comfyanonymous/ComfyUI">ComfyUI</a>, written in Rust.</p>

<p align="center"><b>0.2.0-beta.22</b> — beta: fixes and features land fast, saved workflows stay compatible.
See <a href="CHANGELOG.md">CHANGELOG.md</a>.</p>

<p align="center"><img src="docs/screenshots/graph.png" alt="Comfy-GNOME editing a workflow"></p>

The graph lives in one tile-cached cairo canvas instead of a web view: pan, zoom and node dragging cost no
GPU time, the UI stays responsive on an integrated GPU while ComfyUI renders, and workflows load straight from
the backend's `userdata` folder.

## What it does

- **Launch or attach** — pick your ComfyUI folder and the app runs `main.py` with its `venv` (and stops the server
  when it quits), or attach to a ComfyUI already running elsewhere. Browser-opening scripts are blocked.
- **Graph editing** — open saved workflows in tabs, colour-coded typed wires, move/wire/de-anchor nodes,
  multi-select and rubber band, add/duplicate/delete/collapse/bypass/mute, groups you can create, rename,
  recolour, drag and delete.
- **Widgets in place** — numbers, combos, text, toggles, seeds with `control_after_generate`, subgraph-promoted
  widgets, rgthree Power Lora / Fast Groups Bypasser, and tag-cloud widgets from custom-node packs.
  Every widget row carries its input socket: drag from the dot to feed the parameter a wire.
- **Node resize and snap to grid** — drag the bottom-right grip; positions and sizes snap to
  `Comfy.SnapToGrid.GridSize` while Shift is held or `pysssss.SnapToGrid` is on.
- **Subgraphs** — drill in with a breadcrumb, rename the definition (every instance re-titles, like the web UI),
  clear a subgraph's workflow, `Esc` to go back; inputs and outputs grow as you wire them, like ComfyUI's
  own curved bracket.
- **Prompt editing** — a real text editor for prompt boxes: Ctrl+↑/↓ weights the word or selection
  `(word:1.05)`, Ctrl+Enter applies, Enter inserts a newline, long prompts wrap instead of scrolling out of sight.
- **Link Render Mode** — spline, straight, linear or hidden wires, live from Settings (`Comfy.LinkRenderMode`).
- **Color palettes** — Settings → Appearance: the frontend's Dark, Light, Solarized, Arc, Nord and Github palettes, your web UI custom palettes, and any ComfyUI-format palette JSON in `~/.config/comfy-gnome/themes/`. Appearance → Comfy-GNOME adds an invert-text switch and a **Color Hunt theme** that themes the app from any [colorhunt.co](https://colorhunt.co/) palette.
- **Subgraph library** — saved subgraphs and ComfyUI's blueprints are in the node search; save one with *Add Subgraph to Library*,
  right-click yours to edit or delete.
- **Pictures in and out** — Ctrl+V pastes a picture (or image files) into the selected Load Image or as a new one; copy any preview,
  or drag it straight into another node, the file manager or any other program.
- **Tag suggestions** — Enter accepts, double-tap Enter breaks the line (swappable in Settings).
- **Image preview** — click the dark area to close; the file name sits above or below the picture (your choice in Settings).
- **Context menus** — right-click a node, a subgraph, a group, the group-selection box or empty canvas for the same
  actions as the web UI (reload / convert / properties / modes, edit / unpack / open subgraph, rename / duplicate /
  colour / fit-to-nodes, add node / add group / paste / pin / follow execution / arrange / cleanup).
- **Row menus** — right-click any Power Lora row to toggle it, move it up/down or remove it.
- **Collapsible log** — the Log/Preview pane folds into a thin bar with the `▼`/`▲` toggle, and comes back with
  one click; the bar never disappears.
- **Node Library** — a sidebar page with the backend's 4 700-odd nodes: search across names, paths and
  descriptions, or browse the category tree; click a node to drop it in the middle of the canvas.
- **MTB media browser** — browse ComfyUI's `input/` and `output/` folders (subfolders included, the path is
  editable), a uniform thumbnail grid with a size slider, Ctrl+click / Ctrl+drag multi-select, drop a picture on
  the canvas (a ComfyUI image opens its embedded workflow, anything else becomes a preloaded Load Image node),
  right-click to show the file in your file manager or move the selection to the Trash.
- **Queue** — day-grouped finished runs with durations and thumbnails, All/Completed filter, and any pending,
  running or finished job opens its workflow in a new tab. Clear queue and the pending count share one pill as wide
  as the tabs below; Settings move the count left/right of it (or hide it) and the reload button beside it or out to
  the sidebar edge. Batch arrows can step by N or by odd numbers.
- **Video, audio and animations** — mp4/webm/mkv/mp3/wav/flac… outputs play in the lightbox (GStreamer) and the media browser; gif/webp animate. Lightbox buttons: **Compare** (before/after slider), **Crop**, **Paint** (save, or send to the workflow as a Load Image).
- **Images** — previews on nodes and in the log pane, full-size lightbox with ←/→ stepping over a job's images,
  and LoRA Manager in an in-app window (no host browser) — drop an image from the file manager or the queue onto
  a LoRA card to make it the preview.
- **Extension hooks (WebKitGTK)** — a hidden WebKitGTK page runs custom node packs' own `web/` JavaScript runs against a shim of the ComfyUI frontend, so
  their Settings sections, dynamic inputs, runtime combo lists and hooks (LoRA Manager trigger words, Impact
  wildcard databanks, `Switch (Any)`) behave as they do upstream. HTML/DOM widgets such as LoRA Manager's row editor are drawn by a transparent WebView laid over the cairo canvas, so GTK and web content share one graph (see `docs/WEBKITGTK.md`). Drop a file anywhere on the window, not just
  over a canvas.
- **Live previews + progress** — TAESD, Latent2RGB and auto follow the server's Preview method setting. Frames
  land on the node the backend names as the display node — KSampler, SamplerCustom, or a custom sampler inside a
  subgraph — and the log pane shows the same image. A thin progress strip under the workspace tabs tracks the
  running sampler.
- **Templates** — the backend's template list (categories, search, All / Node graph / Apps) to start from.
- **Settings** — the same categories and keys as the ComfyUI frontend, read from the backend's own setting
  definitions, searchable, with icons.
- **Properties panel** — the toolbar's panel toggle opens the right sidebar for the selected node: Parameters
  (INPUTS / ADVANCED INPUTS, per-row Rename, Show input, Reset to default), Info (description and Inputs / Outputs
  tables) and Settings (Normal / Bypass / Mute, the ten node colours, Pinned). Subgraph instances get the editor
  instead: visible inputs with an eye each, and the hidden parameters of every inner node behind "Show all".
- **Find in workflow** — Ctrl+F searches titles, widget values, prompts, notes, groups and subgraphs — also while
  typing in a prompt (Settings → Comfy-GNOME → "Find in text": close the editor or keep it open).
- **Errors and tooltips** — a failed run outlines the node with a red `!` badge and lists errors in a banner;
  hovering a node or widget shows its description.
- **Reroutes and minimap** — reroute points on wires and a minimap for big graphs (Alt+Shift+M or the button in the log bar).
- **Drag and drop** — drop a workflow `.json` or image from your file manager onto the canvas or tab bar
  (PNG metadata opens the embedded workflow). MP4/WebM metadata is not read yet.
- **List outputs** — outputs that emit a list (`output_is_list`, e.g. easy-use Wildcards) get the frontend's 3×3 grid
  socket instead of a dot.
- **Faithful saving** — writes back to `userdata` preserving everything the editor does not model: an untouched
  open → save leaves the file byte-identical.
- **Optimization reports** — right-click empty canvas → **Comfy Optimization Report** runs the same canvas test as
  the LC123 web report (standing still, panning, panning zoomed out; per-pack node draw time) on this canvas and
  adds what the frontend itself costs (memory, CPU). **System & Model Optimization Report** shows LC123's machine
  test when `ComfyUI_LC123_nodes` is installed. Both save the same CSV layout as the web reports, so they compare
  side by side.

### Canvas speed vs the ComfyUI web frontend

Same workflow (*MOSS Image – Detail*, 25 nodes, 6 groups; the web run's copy had one extra TIPO node and 28
links vs 26), same test, both on software rendering
(web: Thorium `--disable-gpu`, ComfyUI frontend + LC123 report; Comfy-GNOME: Xvfb + llvmpipe). Full CSVs:
[`docs/reports/web-frontend.csv`](docs/reports/web-frontend.csv), [`docs/reports/comfy-gnome.csv`](docs/reports/comfy-gnome.csv).

| Test | Web: fps | Web: draw/frame | Comfy-GNOME: fps | Comfy-GNOME: draw/frame |
|---|---|---|---|---|
| Standing still | 19 | 24.25 ms | 30 | 15.60 ms |
| Panning at your zoom | 18 | 24.12 ms | 33 | 14.27 ms |
| Panning zoomed out (whole workflow) | 16 | 26.02 ms | 60 | **0.56 ms** |

| Per frame | Web | Comfy-GNOME |
|---|---|---|
| Links | 4.2–5.5 ms | 0.04–0.05 ms |
| Groups | 0.13–0.15 ms | 0.22–0.28 ms |
| Pack JavaScript in the frame | easy-use, custom-scripts patch the draw call; 39 blur filters, 35 rAF loops | none — packs never draw a frame |

Zoomed out, Comfy-GNOME stops drawing parameter rows it hides anyway, so the whole workflow costs half a
millisecond. Node draw time is mostly text layout (the prompt and note nodes); the web zoom level for the first
two rows is unknown, Comfy-GNOME ran at 41 %. Memory for the whole app (canvas + the WebKit page running 401
pack extensions) was 1.15 GiB. Run it yourself from the canvas menu to compare on your machine.

Since 0.2.0-beta.17 shaped text is cached between frames: on a 20-node TIPO workflow (same machine, same view)
canvas draw while panning fell from 15.4 ms to 5.4 ms per frame, the slowest prompt box from 6.5 ms to 1.1 ms. The
report's "Frame time while panning" row splits each frame into canvas draw and GTK upload/compositing/vsync wait,
so a frame rate below the display's refresh shows where the rest of the time goes.

<p align="center"><img src="docs/screenshots/queue.png" alt="Queue sidebar with finished runs"></p>

### Themes

The frontend's palettes, an optional themed sidebar, and any [colorhunt.co](https://colorhunt.co/) palette:

<table>
<tr>
<td><img src="docs/screenshots/theme-light.png" alt="Light palette"><br><sub>Light</sub></td>
<td><img src="docs/screenshots/theme-nord.png" alt="Nord palette with themed sidebar"><br><sub>Nord + themed sidebar</sub></td>
</tr>
<tr>
<td><img src="docs/screenshots/theme-solarized.png" alt="Solarized palette with themed sidebar"><br><sub>Solarized + themed sidebar</sub></td>
<td><img src="docs/screenshots/theme-colorhunt.png" alt="Color Hunt palette 222831 393E46 00ADB5 EEEEEE"><br><sub>Color Hunt <code>222831-393E46-00ADB5-EEEEEE</code></sub></td>
</tr>
</table>

## Requirements

- Linux, Wayland or X11 (GTK picks the native backend; `GDK_BACKEND=x11` forces XWayland)
- GTK ≥ 4.14 and libadwaita ≥ 1.5 development packages
- Rust (stable) and `cargo`
- A ComfyUI checkout (the app starts it for you)

## Run

```sh
./launch-system.sh             # native release build; rebuilds when sources change
./launch-flatpak.sh            # Flatpak (GNOME 50 runtime + rust-stable SDK); installs on first run
                               # and rebuilds by itself when the sources are newer than the last build
./launch-flatpak.sh --rebuild  # force a rebuild + reinstall
cargo run                      # debug build for development
```

On the splash screen pick your ComfyUI folder (auto-detected in `~/ComfyUI`, `~/Documents/ComfyUI`, …) and press
**Launch ComfyUI**, or **Skip** to attach to a backend that is already up. In the Flatpak, ComfyUI is started on
the host through `flatpak-spawn --host`.

Scripts and agents can skip the splash: `./launch-system.sh --launch` launches with the saved settings,
`--connect` attaches to a running backend, and `--script`, `--comfy-dir`, `--args`, `--host`, `--port` override them
for one run. `comfy-gnome --queue job.json` hands a workflow (JSON or PNG with embedded workflow) to the running app, which queues it once without opening a tab (click the job in the queue to open it). `comfy-gnome --help` lists the flags.

The app passes its **Port** setting to launch scripts as well as folder launches, so a script must forward `"$@"`
to `main.py` when it sets its own port (the app's port wins). Closing the window stops the whole backend process
group, native or Flatpak — including a script's `python` and browser shim.

## Hotkeys

| Key | Action |
| --- | --- |
| Ctrl+Enter | Run |
| Ctrl+Shift+Enter | Run at front of queue (same as Shift+Run) |
| Hold Shift | Run turns into Queue Prompt (Front); a "Shift" badge and/or underlined tabs show it (Settings → Comfy-GNOME) |
| Ctrl+Alt+Enter | Interrupt |
| `.` | Fit view |
| Esc | Leave subgraph / close lightbox |
| Alt+C | Collapse selected nodes |
| Ctrl+B / Ctrl+M | Bypass / mute |
| Ctrl+G | Group selection |
| Ctrl+S | Save |
| Ctrl+, | Settings |
| Ctrl+N | New blank workflow |
| Ctrl+F | Find in workflow (titles, widget values, prompts, notes, groups, subgraphs) |
| Ctrl+↑/↓ | Weight the word or selection in a prompt |
| ←/→ or PgUp/PgDn | Step through a job's images in the lightbox |
| Ctrl+C (lightbox) | Copy the picture |
| Ctrl+V | Paste nodes or a picture, whichever was copied last |
| Enter, Enter | New line while tag suggestions are open |
| Shift-click | Add to selection (Shift when closing a tab skips the unsaved prompt) |
| Ctrl+click | Toggle a thumbnail in the MTB browser (Ctrl+drag draws a selection rectangle) |

## Development

```
src/main.rs            resources, adw::Application, window, Stack(splash → workspace)
src/splash.rs          launch configuration page
src/backend.rs         launch config, ComfyUI discovery/probe/spawn
src/workspace.rs       OverlaySplitView: sidebar | header + Paned(canvas / log)
src/workspace/         sidebar pages and dialogs (media, library, settings, find, templates, tab menu…)
src/pngmeta.rs         PNG metadata reader (embedded workflow / prompt)
src/canvas/mod.rs      the immediate-mode canvas
src/canvas/tiles.rs    cached drawing: tiles, damage, zoom scaling
src/workflow.rs        workflow JSON parse/serialize, subgraph handling
src/settings_defs.rs   reads the backend's setting definitions
tools/demo/            mock ComfyUI backend used for the screenshots and UI work without models
```

`docs/ARCHITECTURE.md` has the design notes and the coordinate/geometry maths; `docs/TRANSLATION-NOTES.md`
lists what was adapted from Helvum and ComfyUI_frontend.

Every screenshot here comes from `tools/demo/shoot.py` (`cargo build --release && python3 tools/demo/shoot.py`):
each shot starts a private Xvfb display, a throwaway HOME and the mock ComfyUI in `tools/demo/mock_backend.py`, so no
model weights, real outputs or personal settings are involved. The mock simulates generations — Run queues a job, the
KSampler streams noisy-to-clean previews, the result lands in the queue — and its pictures are procedural landscapes
from `tools/demo/scenes.py`. The graph is the hand-made SDXL workflow in `tools/demo/workflow.json`.
`tools/demo/start.sh` leaves the same stack running on display :96 for manual UI work.

## Versioning

Semantic versions, tagged `vX.Y.Z`; `CHANGELOG.md` lists what changed in each one. Until `1.0.0` the app is in
beta, so a `0.x` release may change undocumented internals. The version in Settings → About comes from
`Cargo.toml`, so bump it there and tag the same commit.

## License

GPL-3.0-only. The canvas design is adapted from [Helvum](https://gitlab.freedesktop.org/pipewire/helvum)
(GPL-3.0-only) and the visual constants from ComfyUI_frontend / litegraph (GPL-3.0). Bundled symbolic icons in
`data/icons/` come from the Adwaita icon theme (CC-BY-SA 3.0 / LGPL-3.0).
