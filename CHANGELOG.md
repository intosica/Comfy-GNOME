# Changelog

All notable changes to Comfy-GNOME. Format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
versioning follows [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

The project is in **beta**: the `0.x` versions may change saved behaviour between releases, `1.0.0` is the first
version that promises stability.

## [0.2.0-beta.22] - 2027-01-01

### Added
- Subgraph library: your saved subgraphs (`user/default/subgraphs`, shared with the web UI) and the blueprints ComfyUI and node packs ship are listed in the node search and the Node Library, and insert as independent copies. **Add Subgraph to Library** (node menu, or the save button in the selection toolbar) stores one; right-click yours in a list to edit or delete it.
- Paste pictures from the clipboard: Ctrl+V (or **Paste Image**) fills the selected Load Image node, or adds one at the pointer. Copied image files work too. Whatever was copied last wins, nodes or picture.
- Copy pictures: Ctrl+C / **Copy** in the full-size preview, and **Copy Image** in the menus of the preview pane, queue rows and media browser.
- Drag pictures out to any program (file manager, browser, editor, chat) from the full-size preview, the preview pane, queue rows, the media browser and nodes. The icon under the pointer is a thumbnail of at most 96 px. Settings → Comfy-GNOME → Canvas: dragging a node's picture can move the node instead, as before.
- Settings → Comfy-GNOME → Tag suggestions: what Enter does (accept, or break the line) and the double-tap time (default 300 ms).
- **New Workflow** button in the header bar (left of Open) and Ctrl+N: a blank, unsaved tab.
- `CG_STALL_DEBUG=<ms>` reports on stderr whenever the UI thread was busy for longer than that.

### Changed
- Tag suggestions: a double-tap of Enter breaks the line instead of accepting the tag; the setting above swaps the two. Esc closes the list first, the editor second.
- Canvas drawing: the scene is painted once into cached tiles. Panning moves them, edits and live previews repaint only the tiles they touch, a zoom shows them scaled until the wheel rests. On a 525-node workflow a pan frame went from about 45 ms to under 1 ms on average, a node drag to about 0.3 ms.

### Fixed
- Suggested tags stayed open until a space was typed: after accepting one in front of a comma, when the word was already complete, when the cursor moved away, and when a late reply came in.
- UI freezes: saving the session (every edit rewrote every open tab), decoding pictures and live previews, and parsing `/object_info` and workflows no longer run on the UI thread; background tabs are drawn when first shown; the queue list is updated in place instead of rebuilt for every job.
- No more per-frame callbacks while nothing moves (they kept the window's frame clock running).
- `--queue` no longer opens a tab per job (a batch of 14 froze the app and the desktop); jobs go straight to the queue, click one to open its workflow.
- Finished jobs now appear in the queue without switching tabs (the list only refreshed when the history count changed, which stops at the 100-run cap).
- LoRA/model hover previews in the native selector never showed: the first hover deadlocked the preview fetch on its own model-index lock.
- A node added after deleting another could be saved as the deleted one (ids are reused): e.g. Remove Background (RMBG) came back as CLIP Text Encode on reload. Saved entries now have to match the type too.
- Crash on exit after the LoRA Manager / extension pages were used (`gsk_renderer_dispose: assertion failed: (!priv->is_realized)`): the implant's probe renderer is no longer disposed while realized.
- LoRA/model hover previews no longer vanish for the session after the backend was busy: failed fetches and a partial model index are retried instead of cached.
- Memory: canvas previews no node shows are dropped, and glibc is held to 2 arenas with a periodic trim (a day-long session had grown to ~9.5 GB, mostly swapped).
- Extension log spam (~15k lines/day): the implant now sets the web UI's global `graph` (easy-use runtime) and unwraps `status`/`executing` events like the frontend (pysssss favicon), and drops empty "error: undefined" events.

## [0.2.0-beta.21] - 2026-12-23

### Added
- `--queue FILE…`: hand workflow JSON (or a PNG with embedded workflow) to the running instance over D-Bus; each opens as a tab and is queued once, so agent/script jobs are visible and editable live.

### Fixed
- Deleting a node keeps the connection through it, like the web frontend (`Comfy.Node.BypassAllLinksOnDelete`): removing a LoRA loader between MODEL→MODEL leaves MODEL→MODEL wired.
- LoRA Manager's in-node list no longer switches off while another node overlaps it: only the covered part is masked, and clicks there go to the covering node.
- LoRA Manager rows no longer go blank after undo/redo.
- Copy/Paste (Clipspace) works for Power Lora Loader (rgthree) and LoRA Manager rows, including across loader kinds (Power Lora ↔ LoRA Manager ↔ Load LoRA).
- Queue/canvas image previews retry when the backend is slow (model swaps, high RAM) instead of staying blank; video thumbnails grab one frame via ffmpeg rather than downloading the clip; finished-queue videos each get their own cache file so playback isn't overwritten.
- Undo/redo: no phantom steps after opening, undoing or loading node definitions (which also wiped redo); consecutive edits to the same text box become one step; the initial text of a box is no longer undoable to empty.

## [0.2.0-beta.20] - 2026-12-20

### Added
- Command-line launch for scripts and agents, skipping the splash: `--launch` (same as "Launch ComfyUI" with the saved settings), `--connect` (same as "Skip"), and per-run overrides `--script`, `--comfy-dir`, `--args`, `--host`, `--port` (saved settings untouched). `comfy-gnome --help` lists them; works through `launch-system.sh` too.
- Double-click a group's title to rename it in place, like nodes.
- Batch count: hold Shift on the −/+ buttons, or press Shift+Up/Down, to move by exactly 1 whatever the arrow mode; right-click the count to pick Double / halve, Step by 1, Step by 2 or Odd.
- Finished queue entries show their date and time in small text under the duration.

### Fixed
- Ctrl+click adds/removes nodes from the selection, like Shift+click.
- Jobs queued by other clients (MCP servers, scripts, ComfyChair) now also land in Completed when they finish, not only while pending/running.
- The queue counter includes the running job.
- Re-rendering a node (e.g. LoRA Manager strength arrows) no longer drops it behind overlapping nodes, which hid its in-node widgets until it was reselected.

## [0.2.0-beta.19] - 2026-12-16

### Added
- Settings → Comfy-GNOME → Queue & batch: swap the All/Completed tab order, newest-first live queue, batch arrows "Step by N" / "Odd" modes, and an optional top-bar batch-mode button.
- Queue sidebar header redesigned: Clear queue and the pending count form one joined pill, exactly as wide as the Completed | All tabs below it. The count is a number-only segment (no "queued" word); settings put it left or right of Clear queue or hide it, and put the reload button right or left of the pill or out at the sidebar edge (the pill then spans the full tab width).
- Selecting a node highlights its wires.

### Fixed
- Large batches no longer bog the UI down: queue refreshes are debounced (150 ms) so bursts of WS events cost one `/queue` fetch and rebuild, the live list renders at most 50 rows plus a "+N more pending" row, and the in-memory history stays capped at 100 like the initial load.

### Docs
- New screenshot protocol `tools/demo/shoot.py`: each README image comes from a fresh private X display, a throwaway HOME and the mock backend, which now simulates whole generations — Run queues a job, the KSampler streams noisy-to-clean previews, the result lands in the queue — using procedural landscapes (`tools/demo/scenes.py`) and a hand-made SDXL workflow. Theme gallery in the README (Light, Nord, Solarized, Color Hunt, Arc + minimap).
- Old development screenshots and local notes removed from the repository.

## [0.2.0-beta.18] - 2026-12-14

### Added
- Minimap toggle: Alt+Shift+M (as in the web frontend), a minimap button next to the log's clear button, and a "Minimap" check in the canvas right-click menu; saved as `Comfy.Minimap.Visible`. Before, there was no way to switch the minimap back on once that setting was false.
- Settings → Appearance → **Comfy-GNOME**: "Invert text colours" (flips every text colour on the canvas and in the window) and **Color Hunt theme** — browse Popular/New/Random palettes from colorhunt.co, or paste a palette link or code, to theme the canvas and window from those four colours.

### Changed
- Minimap redesigned: rounded card that follows the palette, with groups, links, coloured nodes and the view frame in the accent colour.

### Fixed
- Custom palettes without `light_theme` (e.g. Milk White) are detected as light from their background, and missing colours are filled from the default light/dark palette like the web frontend does, so text is readable again.
- Button, label and LoRA-row text on the canvas now use the palette's widget text colours instead of fixed greys.

## [0.2.0-beta.17] — 2026-12-13

### Added
- Right-click empty canvas → **Comfy Optimization Report**: the LC123 web report's canvas test (standing still, panning, panning zoomed out; per-pack node draw time) run on this canvas, plus frontend memory, CPU, renderer, display rate and a frame-time split (canvas draw vs GTK upload/compositing/vsync). Copy or save as CSV in the web report's layout. **System & Model Optimization Report** shows LC123's machine test when `ComfyUI_LC123_nodes` is installed. README has a side-by-side with the web frontend.
- List outputs (`output_is_list`) draw as the frontend's 3×3 grid socket instead of a dot.
- Ctrl+F opens Find while typing in a prompt; Settings → Comfy-GNOME → "Find in text" closes the editor (default) or keeps it open and returns to it.
- Settings → Sidebar → "Pinned toggle background": the top-left sidebar button shows its circle only while the sidebar is open (default) or always.
- "Reboot ComfyUI" restarts the backend Comfy-GNOME launched without closing the window (tabs and unsaved edits stay). Scripts and agents: `comfy-gnome --restart-backend` or `gapplication action io.github.comfygnome.ComfyGnome restart-backend`.

### Changed
- Node and group colours are the ComfyUI frontend's exact values, so colours match between the two frontends.
- Canvas text is shaped once and reused between frames: canvas draw while panning is about 3× faster on prompt-heavy workflows.

### Fixed
- Zoomed out (below 40 %), parameter rows that are no longer drawn can't be clicked, dragged, scrolled or hovered.

## [0.2.0-beta.16] — 2026-12-12

### Added
- Holding Shift shows it, like the web UI: Run turns into Queue Prompt (Front) and unsaved dots hide. Settings → Comfy-GNOME → "Shift indicator" adds a "Shift" badge at the bottom right of the canvas (above Log / Preview), underlined tab titles, both, or neither.
- LoRA Manager window: drop an image from the file manager, the queue or the media browser onto a LoRA card to set its preview, as in ComfyUI.

### Fixed
- Node menu: "Copy (Clipspace)" is on every node again (it disappeared on nodes without a picture, and while a sampler showed live previews). It copies the widget values too; "Paste (Clipspace)" fills same-named widgets and the image field, an empty one included.
- Scrolling the queue and opening finished images no longer hitches: thumbnails (queue and media browser) are decoded and downscaled off the main thread instead of decoding full-size renders on it, and the image viewer decodes stills once, in the background.

## [0.2.0-beta.15] — 2026-12-11

### Added
- Native reroutes (the dots the web UI puts on a wire): drawn on wires in the main graph and in subgraphs, saved in the web UI's own format. Alt+drag on a wire adds one, drag moves it, Shift+drag from it branches a new wire, right-click a dot → Delete Reroute, right-click a wire → Add Reroute / Delete Link.

### Changed
- Queue image viewer: Up / Down (arrows, keys, scroll wheel) also moves the highlight in the queue sidebar.

## [0.2.0-beta.14] — 2026-12-11

### Added
- Double-click a node's title to rename it (Enter saves, Esc or clicking elsewhere cancels); double-clicking the subgraph square still enters the subgraph.
- Node menu: Copy Size / Paste Size. Paste only appears for nodes of the same type or nodes whose contents fit that size. Can be hidden in Settings → Comfy-GNOME → Canvas.

### Changed
- Queue image viewer: the ▲ ▼ buttons sit above and below the picture instead of over it.

## [0.2.0-beta.13] — 2026-12-11

### Added
- Image viewer opened from the queue: ▲ ▼ buttons, the Up / Down keys and the scroll wheel move to the previous / next queue run; Left / Right still step through one run's pictures (the "1/N").
- Queue: Ctrl / Shift multi-select, video runs show their first frame as thumbnail.

### Fixed
- Dragging images from the file manager onto Load Image (and Load Video / Audio, other upload nodes) works for JPEG, WebP, GIF and other non-PNG files, and for drops arriving as `file://` text.

## [0.2.0-beta.12] — 2026-12-10

### Changed
- New GNOME-style app icon: the ComfyUI "C" alone, top slightly narrowed for a GNOME perspective, with a darker hard shadow underneath (`tools/gnome_icon.py` regenerates it).
- Progress preview (D2) drag rewritten: follows the pointer without a pivot jump, can be parked with only the grip tab visible at the right edge, stays clamped after a resize, position remembered.

## [0.2.0-beta.11] — 2026-12-09

### Added
- CPU/RAM monitor menu: **Free memory (unload models)** button (same as ComfyUI-Manager's cleanup / comfy-mcp's
  `free_memory`).
- Log: each finished run reports its wall time and peak RAM, and warns when swap grew by 1 GB or more during it
  (models paged out, so the next run loads slower).
- Settings → Comfy-GNOME → Canvas: **Socket hover** (Expand like ComfyUI, Glow, Outline, Off).

### Fixed
- Big memory leak in long sessions with video workflows: the hidden extension page decoded each saved video
  (handed to `<img>` by "Show Image On Menu"/Image Feed) into RAM and never freed it, ~1.2 GB per clip. After an hour
  it held ~12 GB, which pushed ComfyUI's models into swap and made later runs slower than the first one. Video
  URLs on images now load nothing in that page.
- Closing the app outside Flatpak now stops the launch script gracefully (TERM, up to 3 s, then KILL). The group
  kill ran `sh sh -c …` and did nothing, so the script got an immediate SIGKILL and its cleanup trap (e.g. GPU
  clock/power reset) never ran. The same bug made the log claim "the process we launched exited at once".
- Socket hover "Outline" no longer draws a stray line from the ring to elsewhere on the canvas.

## [0.2.0-beta.10] — 2026-12-04

### Added
- Right-click a node with an image → **Copy Image** (fetched only on click). Queue items: **Delete File(s) from Disk…**
  (permanent, confirmed, also removes the history entry).
- Ctrl+F highlights each matched word in node text.
- Settings → Comfy-GNOME: **Batch count arrows** (double/halve like ComfyUI, default, or step by 1) and
  **Resize corner size** (follows zoom like ComfyUI, or static).
- System cursors: crosshair over sockets, diagonal arrows over node/group resize corners.

### Fixed
- Widgets with a connected input (and their `control_after_generate`) can no longer be edited by drag or in the panel.
- Bypassing a node no longer erases the sampler's live preview.
- D2 Nodes' "D2 Progress Preview" is now a native draggable box (live sampler frames, then the first output; click
  opens the lightbox; `D2.ProgressPreview.Visible` hides it). Its DOM copy, which showed as a broken-image square, and
  broken-media placeholders from extension tooltips are hidden.
- Subgraph inputs/outputs are dynamic like ComfyUI's: a curved bracket (draggable, highlights on hover) with a
  trailing empty dot; wiring to it names a new slot and adds another dot. Instances follow the definition.
- Dropped files are handled after the drop handler returns (safeguard against a stuck drag icon).

## [0.2.0-beta.9] — 2026-11-22

### Fixed
- **Canvas died on workflows with an Impact Wildcard Processor** (middle-drag pan, node drag and left-drag pan all
  stopped): its computed combo list was reported to the app as "changed" on every page sync (hundreds of times,
  each one re-rendering the canvas and cancelling the drag, and marking the tab modified). The list is now sent once.
- Middle-drag pans even when the pointer is over an extension page element (LoRA Manager rows).
- **Text boxes for nodes the backend doesn't provide** (e.g. WAS `Text Multiline` while the pack failed to import):
  saved string values stay visible and editable instead of the node having no widgets.
- **Run rejected with "Value not in list"** for picker combos like Impact's "Select to add Wildcard": the saved pick
  is replaced by the placeholder the web UI sends, so the prompt validates.

- LoRA Manager loaders (and every other page-drawn DOM widget) no longer slide off their rows while panning, zooming or dragging a node: the WebView now lives in a `Shift` widget that, at snapshot time, scales/translates the last page frame the page actually painted onto the current canvas view (like a browser compositor), so it tracks motion in the same GTK frame. During node drags and below zoom 0.5 the canvas draws each row's saved value (prompt / "Search LoRAs to add..." placeholder, LoRA rows / "No LoRAs added") instead; the page re-lays out ~150 ms after motion stops.
- rgthree `Label` nodes draw as free text (fontSize / fontColor / backgroundColor / textAlign / padding) instead of opaque white boxes from their `#fff0` colour.

### Added (unreleased, not yet visually verified)
- **LoRA Manager in the node, tuned:** node text boxes now use the canvas' own font/inset/background instead of the page's; the LoRA autocomplete dropdown and its preview card show inside the graph (still at page scale, not zoomed); scrubbing a LoRA strength no longer re-renders the canvas on every mouse move, so it stops stuttering and no stale number is left behind.
- **`ComfyGNOME.LoraRows`** (Settings → Comfy-GNOME → Canvas): `page` keeps the extension's own editor in Lora Loader (LoraManager) like native ComfyUI; `canvas` restores Comfy-GNOME's simpler LoRA row list.
- DOM widgets inside canvas nodes: LoRA Manager's own prompt box + LoRA list now run in the node via a transparent WebKitGTK overlay (live-tested on Xvfb with the real backend). See `docs/WEBKITGTK.md`.

- Extension action-bar buttons/bottom panels as canvas-menu commands; outside-click replay closes extension menus; WebKit context menu hidden; mirror widgets get `widget.node` (Easy-Use lists work); DOM rows grow with the node and scroll internally.
- Link-render button beside the Log/Preview toggle (settings `ComfyGNOME.LinkButton`, `LinkButtonShow`).
- Resize grips: 16 px triangle on nodes and groups, `ComfyGNOME.ResizeSide` left/right, socket hover ring.
- Saved node sizes clamped to ComfyUI's minimum; the small GNOME size is kept in `ComfyGNOME.size`.
- LoRA strength scrubbing, Copy/Paste (Clipspace) on preview nodes, hollow dot on optional sockets.
- Browser drops: `http(s)` URLs, link text and raw picture data are accepted on the canvas and the window; the
  picture is fetched on a worker (ureq now built with `tls`) and goes to the backend's `input/` — no temp files.
- Extension sidebar tabs (`registerSidebarTab`) and nodes' DOM widgets (LoRA Manager's row editor) open from the
  canvas menus ("Extension commands", "Open node UI…") in a window that hosts the implant page.
- Extension commands and keybindings (`app.registerExtension`) exposed as shortcuts and a canvas-menu submenu.

### Added

- **Extension hook runtime (`src/implant/`)**: a hidden WebKitGTK page loads every custom node pack's `web/`
  JavaScript against a shim of the ComfyUI frontend API (`app`, `api`, `ComfyWidgets`, `LGraphNode`, extension
  registration), registers the backend's node definitions there, and mirrors the active tab's graph into it. Canvas
  edits are replayed into that page and whatever the extensions' own code changes comes back as a `changed`
  payload that is applied to the workflow — so extension behaviour is the extension's code, not a Rust copy of it.
- Custom-node **Settings sections come from their own code**: the Language selector and the EreNodes `.csv`
  autocomplete are real drop-downs with the node's own list, and any pack that registers a combo gets the same
  treatment without knowing Comfy-GNOME exists.
- Choices an extension computes **at runtime** are mirrored too: when it defines `options.values` as a getter
  (Impact Pack's wildcard databank), the canvas combo lists those entries. ImpactWildcard en/decoder show the real
  wildcards and insert them through the node's own callback.
- **LoRA Manager opens in the app** (`src/lora_view.rs`): a WebKitGTK window on `{base}/loras` replaces the
  Thorium/Chromium/Firefox launch and its per-display browser profile directory. Works under Flatpak.
- **Ctrl+wheel grows or shrinks the text in prompt widgets** (0.6×–2.5×, one notch = 0.1, wheel down = smaller).
  It applies to multiline/stretchy text rows only — the wrap, the row heights and the in-place editor all follow the
  same scale, and it resets when the app restarts.
- Files dropped anywhere on the window are accepted — sidebar, header, tab strip, splash — not only over an open
  canvas; they land where the active tab puts them, and images still upload into ComfyUI's `input/`.

### Changed

- Text widgets are live `<textarea>`s carrying `widget.inputEl`, so extensions that attach to the element
  (`TextAreaAutoComplete` in pysssss' custom-scripts, LoRA Manager's prompt box) work unchanged.
- The `api` shim implements `clientId` / `initialClientId`, which LoRA Manager's node registration requires.
- The video preview **keeps its mute state and volume** from one clip to the next: the setting is applied to each new
  media stream, and the transport bar records what the user changes.
- The autocomplete list in the in-place prompt editor is an **overlay child instead of a popover**, so the first
  click anywhere else now dismisses the suggestions and commits the text (a popover grabbed the pointer and only
  swallowed that click).

### Fixed

- Impact Pack's `Switch (Any)` grows an optional input when one of its inputs is connected.
- Escape closes the video preview even after a click on the video (the key handler now also sits on the window in
  the capture phase — the transport controls took the focus and ate the key).
- Settings no longer show **Modern Node Design (Nodes 2.0)**: it switches the web frontend's Vue renderer, which has
  no effect here, so offering it only invited confusion.
- Editing a LoRA Manager prompt in the canvas refreshes the LoRA rows and the TriggerWord Toggle node: the prompt
  callback posts to `/api/lm/loras/get_trigger_words`, the backend emits `trigger_word_update`, and the tag widget's
  value comes back into the workflow.

## [0.2.0-beta.8] — 2026-11-17

### Changed

- The **Clear queue** button now has a soft red backing.

### Fixed

- Clicking pause (or any transport control) on the video preview no longer closes it.
- Dropping a file from the file manager onto an open canvas now works (one drop target for files and in-app images).
- The pencil icon on the launch screen no longer shows a broken placeholder under the `gnome` icon theme.

## [0.2.0-beta.7] — 2026-11-16

### Added

- **Video and audio viewing**: outputs under `images`, `gifs` (VHS), `video` and `audio` are now picked up from
  live runs and history. mp4/webm/mkv/mov/avi and mp3/wav/flac/ogg/m4a open in the lightbox with a GStreamer
  player (controls, looping). The media browser lists them as icon tiles and plays them on double-click.
- **Animated gif / webp / apng** play in the lightbox instead of showing the first frame.
- **Image tools in the lightbox**: *Compare* (before/after slider against the next picture), *Crop*
  (drag a rectangle) and *Paint* (freehand, colour + size, undo). Crop and Paint can *Save As…* or *Use in
  Workflow* (uploads the result and adds a Load Image node).

## [0.2.0-beta.6] — 2026-11-16

### Added

- **Find in workflow (Ctrl+F)**: a browser-style find bar. It searches everything the workflow holds, not just
  node text boxes: node titles and types, ids, widget labels and values (prompts, notes, combos, numbers), socket
  names, properties and group titles, including inside subgraphs. All matching nodes are outlined, Enter /
  Shift+Enter (or Ctrl+G) step through them and the view jumps to each, entering subgraphs when needed.
- **Parameter tooltips**: hovering a widget shows the node definition's tooltip for that input.

## [0.2.0-beta.5] — 2026-11-16

### Added

- **Error reporting**: a failed run outlines the offending node in red with a `!` badge and lists the errors in a
  banner on the canvas (click a line to jump to the node, ✕ to dismiss). Rejected prompts (validation errors) are
  mapped to their nodes too.
- **Node tooltips**: hovering a node shows its description (or its error message).
- **Reroute nodes**: drawn as a compact pill; `Reroute` is available in the add-node menu even though the backend
  does not list it.
- **Minimap** (bottom-right): click or drag to pan; toggle with `Comfy.Minimap.Visible`.

## [0.2.0-beta.4] — 2026-11-16

Runs natively on Wayland (COSMIC); the Flatpak launches again.

### Fixed

- Clicks landed in the wrong place and the window did not fit the screen on Wayland desktops with fractional
  scaling (Pop!_OS COSMIC): the launchers forced `GDK_BACKEND=x11`, i.e. XWayland. GTK now picks Wayland by
  itself; `GDK_BACKEND=x11 ./launch-system.sh` still forces X11.
- The Flatpak did not start ("Failed to open display"): the manifest forced X11 while only the Wayland socket
  was available. The `--env=GDK_BACKEND=x11` finish-arg is gone.

## [0.2.0-beta.3] — 2026-11-09

Context menus, quick-search dismissal, group snapping, workflow folders and a narrower sidebar.

### Added

- **Right-click menus** for nodes, subgraphs, groups, the group-selection box and the canvas, matching
  `reference/Node Right-Click.png`, `Subgraph Right-Click.png`, `Group Right-Click.png`, `Group Select.png` and
  `Grid Right-Click.png`: node reload/convert/properties/queue/mode, subgraph edit/unpack/open, group rename /
  duplicate / colour / convert-to-subgraph / fit-to-nodes, arrange selection, palette picker, and the canvas
  cleanup / reboot / add-node / add-group / paste / pin / follow-execution actions (`src/workspace/menus.rs`).
- **Comfy-GNOME** settings has its own APPLICATION SETTINGS entry under *Comfy* and above *Lite Graph* (mono-white
  app icon), instead of living under *Appearance*.
- **Left sidebar colour** (Settings → Comfy-GNOME → Sidebar, `ComfyGNOME.SidebarTheme`): *Original* keeps
  libadwaita's grey, *Theme* paints the bar with the palette's menu colour (follows palette switches).

### Changed

- The left sidebar squeezes in smoother steps: the size classes carry 12 px of hysteresis (no flapping on a
  threshold), the drag writes a single fraction instead of three min/max widths, the bar can be narrowed to a
  160 px rail, and the search field hides below 200 px where it cannot be typed in.

### Fixed

- The quick node browser (double-click on empty canvas) now closes when clicking anywhere off its card — the
  canvas, the dimmed area, or another control.
- Groups snap to the grid when moved and resized (Shift or `Comfy.SnapToGrid.GridSize`), with the group's nodes
  riding along.
- Workflow subfolders from the backend's `userdata` listing appear in the sidebar as folder rows (collapsible),
  and a workflow stays visible while every ancestor folder is open (the list filter used to drop nested names).

## [0.2.0-beta.2] — 2026-11-09

Palettes, lightbox captions and the Settings dialog, on top of the properties panel.

### Added

- **Color palettes** — Settings → Appearance → *Color Palette* lists the frontend's Dark, Light, Solarized, Arc, Nord and
  Github palettes (`data/palettes/*.json`), the web UI's custom palettes (`Comfy.CustomColorPalettes`) and any
  ComfyUI-format JSON in `~/.config/comfy-gnome/themes/` (Import button copies one there). Applies to the canvas
  (background, grid, nodes, sockets, widgets) and recolours the GTK chrome. Stored in `Comfy.ColorPalette`.
  `src/theme.rs` is the single place to add another palette source.
- **Image preview file name** (Settings → Appearance → Comfy-GNOME): "name - 1/3" is drawn outside the picture, below
  (default) or above (`ComfyGNOME.PreviewCaption`).

### Changed

- Image preview is a scrim over the window: clicking the dark area (anywhere off the picture and its buttons) closes it.
- *Text Editor* setting (was "Text boxes") now reads "Legacy (pop-up editor)" / "Edit in place".

### Fixed

- Settings opened before the backend connected never got its APPLICATION SETTINGS (first "Loading…" forever, then an
  empty list): closing hides the window and reopening re-presented that stale copy. The dialog now waits for the
  backend and fills itself in, hidden or not.
- Settings could sit on "Loading…" forever: a panic in the definition scan (or a stalled backend) is now contained —
  a bad file is skipped, fetching has a 30 s budget, and a failed scan falls back to the stored keys with an error in the footer.
- Settings showed placeholder string names for core settings: the definition scan skipped the frontend chunk
  that now holds the core list. Real names, categories and dropdowns are back (Comfy, Lite Graph, Appearance, Mask Editor).

## [0.2.0-beta.1] — 2026-11-09

Properties panel, tracked against the ComfyUI 1.60.0 frontend (`src/components/rightSidePanel/`).

### Added

- **Properties panel** — "Toggle Properties Panel" in the toolbar opens a right sidebar with Parameters, Info and
  Settings tabs for the selected node.
  - Parameters: INPUTS and ADVANCED INPUTS sections with reload and collapse, promoted subgraph inputs, and a
    per-row ⋮ menu (Rename, Show input, Reset to default).
  - Info: node name, description, and Inputs / Outputs tables; shown only for a single plain node.
  - Settings: node state (Normal / Bypass / Mute), the ten litegraph node colours, and Pinned.
  - Subgraph instances get the editor view instead: SHOWN ON NODE with Hide all, HIDDEN / NESTED PARAMETERS with
    Show all, and an eye per row that promotes or demotes the input.
- Close button on the panel header; the panel header carries the window controls while the panel is open.

### Fixed

- The panel stopped following the canvas selection after a field in it had been focused.
- The subgraph editor closed itself on every refresh, and lost its scroll position and the ADVANCED INPUTS fold
  when a value was edited.
- The panel did not react to changes of title, node state, colour, Pinned, node properties, or values inside a
  subgraph.
- "Show all" and "Hide all" were swapped, and the hidden list omitted widgets without an input socket.
- The colour swatches never showed which colour was current.
- Node colour, background colour and edited properties were not written back on save; a focus-out with an
  unchanged value marked the workflow modified.
- Showing an input on an older-style subgraph (promotions kept in `properties.proxyWidgets`) put it at the top of
  the node instead of the end.

## [0.1.0] — 2026-11-09

Untagged baseline before the properties panel work (no release artifact): launch or attach to a ComfyUI backend, edit workflows in a cairo canvas, and browse the
backend's media, queue, templates and settings.

- Launch or attach: starts `main.py` with the checkout's `venv` and stops it on quit; browser-opening launchers are
  blocked; the Flatpak starts ComfyUI on the host through `flatpak-spawn --host`.
- Graph editing: typed wires, move / wire / de-anchor, rubber band and multi-select, add / duplicate / delete /
  collapse / bypass / mute, groups, snap to grid, link render modes, node resize.
- Widgets in place: numbers, combos, text, toggles, seeds with `control_after_generate`, subgraph-promoted
  widgets, rgthree Power Lora / Fast Groups Bypasser and tag-cloud widgets, each with its input socket.
- Subgraphs: drill in with a breadcrumb, rename the definition, clear a subgraph's workflow, `Esc` back.
- Prompt editor with `(word:1.05)` weighting.
- Node Library (≈4 700 nodes from the backend), MTB media browser with thumbnails and drag-to-canvas, queue with
  day groups and thumbnails, image lightbox, live TAESD / Latent2RGB previews and a progress strip.
- Templates, backend-driven Settings, faithful saving (an untouched workflow round-trips byte-identically).

[0.2.0-beta.11]: https://github.com/intosica/Comfy-GNOME/releases/tag/v0.2.0-beta.11
[0.2.0-beta.10]: https://github.com/intosica/Comfy-GNOME/releases/tag/v0.2.0-beta.10
[0.2.0-beta.3]: https://github.com/intosica/Comfy-GNOME/releases/tag/v0.2.0-beta.3
[0.2.0-beta.2]: https://github.com/intosica/Comfy-GNOME/releases/tag/v0.2.0-beta.2
[0.2.0-beta.1]: https://github.com/intosica/Comfy-GNOME/releases/tag/v0.2.0-beta.1
