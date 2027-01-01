// SPDX-License-Identifier: GPL-3.0-only
//! Main workspace shell: header bar, sidebar (workflows/queue), canvas, log panel.

use crate::{api, backend, canvas, graph_view, imgtools, prompt, registry, workflow};
use adw::{gio, glib, gtk, prelude::*};
use serde_json::Value;
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::Duration;

const MAX_LOG_LINES: i32 = 5000;

#[derive(Clone)]
pub struct Workspace {
    pub root: gtk::Widget,
    title: adw::WindowTitle,
    log: gtk::TextView,
    proc: Rc<RefCell<Option<backend::Backend>>>,
    /// What `start` was given, so the backend can be relaunched in place.
    launch: Rc<RefCell<Option<backend::LaunchConfig>>>,
    pub client: Rc<RefCell<Option<api::Client>>>,
    pub registry: Rc<RefCell<registry::Registry>>,
    tabs: adw::TabView,
    docs: Rc<RefCell<Vec<DocRef>>>,
    wf_list: gtk::ListBox,
    /// Sidebar row index → workflow file path (rows never reorder, only hide).
    files: Rc<RefCell<Vec<String>>>,
    /// Expanded workflow folders (relative paths).
    wf_open: Rc<RefCell<std::collections::HashSet<String>>>,
    crumbs: gtk::Box,
    back: gtk::Button,
    queue_list: gtk::ListBox,
    /// Serialised last `/queue` + `/history` snapshot — skip rebuilding identical lists.
    queue_key: Rc<RefCell<String>>,
    queue_rows: Rc<RefCell<QueueRows>>,
    /// Prompt ids live in the last /queue snapshot: one that drops out finished, even if another
    /// client (MCP, scripts, ComfyChair) queued it and we never got its per-client WS events.
    live_ids: Rc<RefCell<Vec<String>>>,
    /// A `/queue` fetch is already scheduled — WS event bursts coalesce into one.
    queue_due: Rc<std::cell::Cell<bool>>,
    /// Queue row a Shift+click range starts from (prompt id of the last plain / Ctrl click).
    q_anchor: Rc<RefCell<String>>,
    /// Finished runs, oldest first (`GET /history`) — the queue's "Completed" list.
    history: Rc<RefCell<Vec<api::HistoryEntry>>>,
    /// Queue filter: `true` = only finished runs.
    queue_done: Rc<std::cell::Cell<bool>>,
    q_clear: gtk::Button,
    q_count: gtk::Button,
    /// Re-applies the Queue / batch settings to the sidebar bar and the top-bar batch button.
    queue_ui: Rc<dyn Fn()>,
    /// Queue-row thumbnails, keyed by `/view` query.
    thumbs: Rc<RefCell<std::collections::HashMap<String, gtk::gdk::Texture>>>,
    /// Thumbnail keys with a fetch in flight (the list rebuilds on every status event).
    thumb_busy: Rc<RefCell<std::collections::HashSet<String>>>,
    /// Images the Preview tab is showing (caption, `/view` query) — what a click enlarges.
    preview_items: Rc<RefCell<Vec<(String, String)>>>,
    monitor: gtk::Label,
    monitor_detail: gtk::Label,
    monitor_btn: gtk::MenuButton,
    /// Last monitor sample `(RAM %, swap used bytes)` and the running job's watch.
    mem: Rc<std::cell::Cell<(f64, f64)>>,
    run_watch: Rc<RefCell<Option<RunWatch>>>,
    preview: gtk::Picture,
    preview_caption: gtk::Label,
    preview_empty: gtk::Box,
    /// Batch count: how many copies of the prompt Run queues (frontend `batchCount`).
    count: gtk::SpinButton,
    /// Workflows of the prompts we queued, by prompt id — `/history` keeps `extra_pnginfo`
    /// only for clients that sent it, so this is the reliable "open job workflow".
    job_wf: Rc<RefCell<std::collections::HashMap<String, Value>>>,
    bottom: adw::ViewStack,
    /// Tab that queued the prompt now running (receives output previews / running outline).
    run_doc: Rc<RefCell<Option<std::rc::Weak<RefCell<Doc>>>>>,
    /// Ctrl+F find bar.
    find: Rc<find::Find>,
    /// Native D2 Progress Preview box (d2-nodes-comfyui).
    d2: Rc<d2preview::D2>,
    /// Favourite workflow files (`workflows/.index.json`).
    bookmarks: Rc<RefCell<std::collections::HashSet<String>>>,
    temp_seq: Rc<std::cell::Cell<u32>>,
    /// Backend reachable (websocket up). Off → requests are skipped instead of spamming errors.
    online: Rc<std::cell::Cell<bool>>,
    /// `pysssss.SnapToGrid` + `Comfy.SnapToGrid.GridSize`, mirrored onto every canvas.
    snap: Rc<RefCell<(bool, f64)>>,
    /// When the graph was last replaced wholesale (undo/redo, open): extension hooks that
    /// answer it belong to that state, not to a new undo step that would wipe redo.
    settle: Rc<std::cell::Cell<Option<std::time::Instant>>>,
    /// Last value-widget edit (tab+node+widget, when): repeats within a second fold into
    /// one undo step (spin-button clicks, arrow steps, panel spinners).
    last_edit: Rc<RefCell<Option<(String, std::time::Instant)>>>,
    /// ComfyUI install folder — the MTB panel browses `<it>/input` and `<it>/output`.
    root_dir: Rc<RefCell<Option<std::path::PathBuf>>>,
    /// The MTB panel, once built (it owns its own state).
    media: Rc<RefCell<Option<media::Media>>>,
    /// Bottom-dock collapse toggle, so panels can expand the dock when they need it.
    collapse: gtk::ToggleButton,
    /// `Comfy.LinkRenderMode` for every canvas (-1 hidden, 0 straight, 1 linear, 2 spline).
    link_mode: Rc<std::cell::Cell<i32>>,
    last_link: Rc<std::cell::Cell<i32>>,
    /// `Comfy.Execution.PreviewMethod` sent as `extra_data.preview_method`.
    preview_method: Rc<RefCell<String>>,
    /// Thin sampler-progress strip under the workspace tabs.
    progress: gtk::ProgressBar,
    /// Queue-page interrupt button (enabled only while something is running).
    interrupt_btn: gtk::Button,
    /// Header cancel button, the red X beside Run in the web action bar.
    stop_btn: gtk::Button,
    /// `Comfy.Workflow.Persist`: remember tabs, drafts and viewports across launches.
    persist: Rc<std::cell::Cell<bool>>,
    /// True while replaying the saved session; suppresses writes of the partial state.
    restoring: Rc<std::cell::Cell<bool>>,
    /// A save is already scheduled (coalesces canvas-change bursts).
    session_queued: Rc<std::cell::Cell<bool>>,
    /// A session write is running in a worker.
    session_busy: Rc<std::cell::Cell<bool>>,
    /// Right-hand properties panel and the split that holds it.
    panel: panel::Panel,
    panel_split: adw::OverlaySplitView,
    /// Setting "pin sidebar toggle": float the toggle in the window's top-left corner.
    pin_toggle: Rc<dyn Fn(bool)>,
    pinned: Rc<std::cell::Cell<bool>>,
}

mod addnode;
mod blueprints;
mod d2preview;
mod ere;
mod find;
mod library;
mod masking;
mod menus;
mod media;
mod panel;
pub(crate) mod pictures;
mod reaper;
mod report;
mod session;
mod settings;
mod templates;
pub(crate) mod tabmenu;

use menus::{danger, item, item_i, Entry};

type DocRef = Rc<RefCell<Doc>>;

/// One open workflow file = one tab, with its own canvas and subgraph path.
/// A finished queue run in the lightbox: (pictures as (name, query), first shown, prompt id).
type Job = (Vec<(String, String)>, usize, String);

struct Doc {
    file: String,
    wf: workflow::Workflow,
    /// Subgraph definitions drilled into, outermost first.
    path: Vec<String>,
    canvas: canvas::Canvas,
    page: adw::TabPage,
    /// Edited since the last save (shown as a dot on the tab).
    dirty: bool,
    /// Not stored on the server (dropped image, duplicate): no rename/bookmark, Save = Save As.
    temp: bool,
    /// Root node id → `/view` query keys of its last execution outputs.
    outputs: std::collections::HashMap<String, Vec<String>>,
    /// Path of the graph currently drawn on this doc's canvas (drill-in / back refits on change).
    rendered: Vec<String>,
    /// Undo history: whole-workflow snapshots (viewport stripped), like the web `ChangeTracker`.
    undo: Vec<Value>,
    redo: Vec<Value>,
    /// Snapshot of the current state (what an edit is diffed against).
    snap: Value,
    /// The canvas has never been filled from the model (a restored tab not looked at yet). It is
    /// empty, so `sync_doc` must not copy it back.
    blank: bool,
    /// Needs rendering again before it is shown (node definitions or row settings changed).
    stale: bool,
    /// Viewport to apply when a blank tab is first shown.
    view: Option<(f64, (f64, f64))>,
    /// Workflow text of the last session save; `None` once the model changed.
    session: Option<std::sync::Arc<str>>,
    /// Counts model changes (a save that finishes late must not claim to be current).
    edits: u64,
}

/// What the queue sidebar shows, to update it in place.
#[derive(Default)]
struct QueueRows {
    /// Rows of running and pending jobs (and notices) above the finished runs.
    live: i32,
    /// Finished runs listed, oldest first.
    ids: Vec<String>,
    /// Day of the topmost heading.
    day: String,
    /// Older runs are listed too: the user scrolled down to them.
    all: bool,
}

/// Finished runs listed before anyone scrolls. A hundred rows cost half a second to lay out.
const RUNS_SHOWN: usize = 30;

/// Widget name of a day heading in the queue list.
const DAY_ROW: &str = "queue-day";

fn day_row(day: &str) -> gtk::ListBoxRow {
    let l = gtk::Label::builder().label(day).halign(gtk::Align::Start).margin_start(12).margin_top(10).margin_bottom(2).css_classes(["dim-label", "caption"]).build();
    gtk::ListBoxRow::builder().child(&l).selectable(false).activatable(false).name(DAY_ROW).build()
}

fn live_is_empty(done_only: bool, q: &api::Queue) -> bool {
    done_only || (q.running.is_empty() && q.pending.is_empty())
}

/// How to get from the listed runs `old` to `new` (both oldest first) without a rebuild:
/// (runs added at the end, runs dropped from the start). `None` when anything else changed.
fn run_update(old: &[String], new: &[String]) -> Option<(usize, usize)> {
    let dropped = old.iter().position(|o| Some(o) == new.first())?;
    let kept = old.len() - dropped;
    (new.len() >= kept && old[dropped..] == new[..kept]).then(|| (new.len() - kept, dropped))
}

impl Doc {
    /// The model may have changed: its text from the last session save is stale. Called by
    /// `sync_doc` and `render_doc`, one of which every edit goes through.
    fn touched(&mut self) {
        self.session = None;
        self.edits += 1;
    }
}

/// ponytail: full JSON snapshots, cap 50; diff-based history if huge workflows make this slow.
const UNDO_MAX: usize = 50;

/// LiteGraph's `node_colors` (name, title `color`, body `bgcolor`, `groupcolor`), exactly as
/// ComfyUI_frontend 1.60 offers them, written verbatim so the web frontend recognises the choice.
pub(crate) const NODE_COLORS: [(&str, &str, &str, &str); 9] = [
    ("Red", "#322", "#533", "#A88"),
    ("Brown", "#332922", "#593930", "#b06634"),
    ("Green", "#232", "#353", "#8A8"),
    ("Blue", "#223", "#335", "#88A"),
    ("Pale blue", "#2a363b", "#3f5159", "#3f789e"),
    ("Cyan", "#233", "#355", "#8AA"),
    ("Purple", "#323", "#535", "#a1309b"),
    ("Yellow", "#432", "#653", "#b58b2a"),
    ("Black", "#222", "#000", "#444"),
];

/// Menu swatch for a node colour: the body colour lifted like the panel draws it.
fn node_swatch(bg: &str) -> u32 {
    let (r, g, b) = panel::lighten(crate::canvas::parse_color(bg).unwrap_or(0), 0.3);
    let c = |v: f64| (v * 255.0).round() as u32;
    (c(r) << 16) | (c(g) << 8) | c(b)
}

/// Single-quote a path for `sh` (`'` becomes `'\''`).
fn shq(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Workflow JSON without the viewport (panning is not an edit).
fn snapshot(wf: &workflow::Workflow) -> Value {
    let mut v = wf.to_json();
    if let Some(e) = v.get_mut("extra").and_then(Value::as_object_mut) {
        e.remove("ds");
    }
    v
}

/// Title text of a workflow row. libadwaita < 1.6 makes `AdwActionRow` a `GtkListBoxRow`
/// itself, so the title can live on the row or on its child — handle both.
/// Swap a folder row's chevron icon (the one image showing a pan-* icon).
fn set_chevron(w: &gtk::Widget, open: bool) {
    let mut c = w.first_child();
    while let Some(ch) = c {
        if let Some(img) = ch.downcast_ref::<gtk::Image>() {
            if img.icon_name().is_some_and(|n| n.starts_with("cg-lucide-chevron-")) {
                img.set_icon_name(Some(if open { "cg-lucide-chevron-down-symbolic" } else { "cg-lucide-chevron-right-symbolic" }));
                return;
            }
        }
        set_chevron(&ch, open);
        c = ch.next_sibling();
    }
}

fn row_title(row: &gtk::ListBoxRow) -> String {
    if let Some(r) = row.downcast_ref::<adw::ActionRow>() {
        return r.title().to_string();
    }
    row.child().and_then(|c| c.downcast::<adw::ActionRow>().ok()).map(|r| r.title().to_string()).unwrap_or_default()
}

/// The graph the tab is currently showing (root or the drilled-into subgraph).
/// Which graph the implant mirrors: the tab and the subgraph level shown.
fn mirror_key(doc: &DocRef, d: &Doc) -> String {
    format!("{:p}/{}", Rc::as_ptr(doc), d.path.join("/"))
}

fn graph_ref(d: &Doc) -> &workflow::Graph {
    d.path.last().and_then(|p| d.wf.subgraphs.get(p)).map(|s| &s.graph).unwrap_or(&d.wf.root)
}

fn graph_mut(d: &mut Doc) -> &mut workflow::Graph {
    match d.path.last().cloned() {
        Some(p) => &mut d.wf.subgraphs.get_mut(&p).expect("drilled subgraph vanished").graph,
        None => &mut d.wf.root,
    }
}

/// Hover previews for model files in every combo list (`canvas::widgets::edit_combo`).
/// The model index loads on first hover (worker thread); textures are cached per option.
/// ponytail: index never refreshes while connected; reconnect re-installs it.
fn install_model_previews(client: api::Client) {
    use crate::model_preview::{fetch, Index};
    use std::collections::HashMap;
    type Cb = Box<dyn FnOnce(Option<gtk::gdk::Texture>)>;
    // Only a complete index is kept: one loaded while the backend was swamped retries next hover.
    let index: std::sync::Arc<std::sync::Mutex<Option<std::sync::Arc<Index>>>> = Default::default();
    let cache: Rc<RefCell<HashMap<String, Option<gtk::gdk::Texture>>>> = Default::default();
    let pending: Rc<RefCell<HashMap<String, Vec<Cb>>>> = Default::default();
    canvas::widgets::set_preview_provider(Rc::new(move |option: &str, cb: Cb| {
        if let Some(t) = cache.borrow().get(option) {
            return cb(t.clone());
        }
        let mut p = pending.borrow_mut();
        if let Some(waiting) = p.get_mut(option) {
            return waiting.push(cb);
        }
        p.insert(option.to_owned(), vec![cb]);
        let (client, index, cache, pending, key) = (client.clone(), index.clone(), cache.clone(), pending.clone(), option.to_owned());
        glib::spawn_future_local(async move {
            let k = key.clone();
            // (bytes, final): only a definite answer is cached; timeouts under load are retried.
            let (bytes, fin) = gio::spawn_blocking(move || {
                // Own statement: a guard held across the `or_else` below would deadlock on re-lock.
                let cached = index.lock().unwrap().clone();
                let ix = cached.or_else(|| {
                    let ix = std::sync::Arc::new(Index::load(&client)?);
                    *index.lock().unwrap() = Some(ix.clone());
                    Some(ix)
                });
                match ix.as_ref().map(|ix| ix.get(&k)) {
                    None => (None, false),               // index failed: retry later
                    Some(None) => (None, true),          // not a model file
                    Some(Some(e)) => { let b = fetch(&client, e); let ok = b.is_some(); (b, ok) }
                }
            })
            .await
            .unwrap_or((None, false));
            let tex = bytes.and_then(|b| gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(b)).ok());
            if fin {
                cache.borrow_mut().insert(key.clone(), tex.clone());
            } else {
                eprintln!("[preview] no preview for {key:?} (not cached, retried on next hover)");
            }
            for cb in pending.borrow_mut().remove(&key).unwrap_or_default() {
                cb(tex.clone());
            }
        });
    }));
}

/// A few static rules on top of libadwaita (no animations, no blur: nothing that costs GPU).
fn load_css() {
    let css = gtk::CssProvider::new();
    css.load_from_string(
        ".queue-thumb { border-radius: 6px; }
         tabbar.cg-shift tab label { text-decoration: underline; }
         .cg-shift-badge { padding: 4px 12px; border-radius: 6px; font-weight: bold; }
         popover.cg-menu > contents { padding: 0; }
         button.cg-menu-row { font-weight: normal; min-height: 30px; padding: 2px 4px; }
         textview.prompt-editor, textview.prompt-editor text { font-size: 11.5pt; }
         popover.prompt-popover > contents { padding: 8px; }
         scrolledwindow.inline-editor { border-radius: 4px; box-shadow: 0 0 0 2px @accent_bg_color; background: #151515; }
         textview.inline-editor, textview.inline-editor text { background: #151515; color: #dddddd; caret-color: #ffffff; }
         box.mtb-band { background: alpha(@accent_bg_color, 0.25); border: 1px solid @accent_bg_color; border-radius: 4px; }
         box.mtb-thumb, window.mtb-thumb { border-radius: 4px; }
         box.mtb-tile { padding: 4px; border-radius: 8px; }
         box.mtb-tile.mtb-selected { background: alpha(@accent_bg_color, 0.32); box-shadow: inset 0 0 0 2px @accent_bg_color; }
         box.addnode { border-radius: 12px; border: 1px solid @borders; box-shadow: 0 8px 32px rgba(0,0,0,0.5); }
         .cg-scrim-light { background: rgba(0,0,0,0.45); }
         text.ns-input, .ns-input { font-size: 1.05em; }
         button.ns-chip { border-radius: 999px; padding: 3px 12px; min-height: 0; background: alpha(@window_fg_color, 0.08); font-size: 0.92em; }
         button.ns-chip.active { background: @window_fg_color; color: @window_bg_color; }
         button.ns-chip.has-sel, button.ns-chip.ns-applied { box-shadow: inset 0 0 0 1px alpha(@window_fg_color, 0.55); }
         button.ns-chip > box, menubutton.ns-chip > button { padding: 0; }
         menubutton.ns-chip > button { border-radius: 999px; padding: 3px 12px; min-height: 0; background: alpha(@window_fg_color, 0.08); }
         menubutton.ns-chip.has-sel > button { box-shadow: inset 0 0 0 1px alpha(@window_fg_color, 0.55); }
         button.ns-cat { font-weight: normal; border-radius: 6px; padding: 6px 10px; min-height: 0; background: none; box-shadow: none; }
         button.ns-cat:hover { background: alpha(@window_fg_color, 0.06); }
         button.ns-cat.exp { background: alpha(@window_fg_color, 0.1); }
         button.ns-cat.sel { background: alpha(@window_fg_color, 0.16); }
         label.ns-pill { border-radius: 999px; padding: 0 8px; font-size: 0.78em; background: alpha(@window_fg_color, 0.14); }
         list.ns-list { background: none; }
         list.ns-list > row { border-radius: 8px; margin: 2px 8px; }
         popover.ns-pop > contents { padding: 8px; }
         popover.ns-pop button.ns-opt, popover.ns-pop button { font-weight: normal; }
         .side-s { font-size: 0.92em; }
         .side-s searchentry, .side-s entry { min-width: 0; }
         .side-s row, .side-s list > row { padding-left: 0; padding-right: 0; }
         .side-s headerbar { padding-left: 2px; padding-right: 2px; }
         .side-xs { font-size: 0.82em; }
         .side-xs searchentry > text { min-width: 0; }
         .side-xs togglebutton { padding: 4px 3px; min-width: 0; }
         .side-xs button { padding: 3px 4px; min-width: 0; }
         .side-xs headerbar { padding-left: 0; padding-right: 0; min-height: 36px; }
         .side-xs row { min-height: 0; padding-top: 2px; padding-bottom: 2px; }
         button.sidebar-reveal { background: alpha(black, 0.55); border: 1px solid alpha(white, 0.14); min-width: 5px; min-height: 0; padding: 0; margin: 8px 3px; border-radius: 999px; box-shadow: none; opacity: 0; transition: opacity 150ms; }
         button.sidebar-reveal.near { opacity: 1; }
         button.sidebar-reveal:hover { background: alpha(black, 0.8); border-color: alpha(white, 0.35); }
         box.selection-toolbar { padding: 2px 4px; border-radius: 11px; }
         box.selection-toolbar button, box.selection-toolbar menubutton > button { padding: 3px 5px; min-width: 0; min-height: 0; border-radius: 7px; }
         box.selection-toolbar image, box.selection-toolbar drawingarea { -gtk-icon-size: 15px; }
         box.dock-bar { padding: 3px 6px; border-top: 1px solid alpha(currentColor, 0.12); background: alpha(currentColor, 0.04); }
         box.prop-panel { background: @headerbar_bg_color; border-left: 1px solid alpha(currentColor, 0.14); }
         label.prop-heading { font-size: 0.76em; font-weight: 700; opacity: 0.55; letter-spacing: 0.06em; margin-top: 8px; }
         label.prop-name { font-size: 0.92em; }
         label.prop-type { font-size: 0.78em; opacity: 0.5; }
         button.prop-eye { padding: 1px 4px; min-width: 0; min-height: 0; opacity: 0.6; }
         button.prop-eye:hover { opacity: 1; }
         expander.prop-section > title { font-weight: 700; font-size: 0.86em; }
         button.prop-tab { padding: 1px 9px; min-height: 20px; border-radius: 6px; font-size: 0.86em; opacity: 0.7; }
         button.prop-tab:checked { background: alpha(currentColor, 0.1); opacity: 1; }
         button.prop-tab:disabled { opacity: 0.4; }
         scrolledwindow.prop-text { border-radius: 6px; border: 1px solid alpha(currentColor, 0.14); }
         scrolledwindow.prop-text textview, scrolledwindow.prop-text textview text { background: none; }
         togglebutton.dock-tab { padding: 2px 12px; min-height: 22px; border-radius: 999px; }
         togglebutton.dock-tab:checked { background: alpha(@accent_bg_color, 0.2); color: @accent_color; }
         textview.log-view { font-size: 9.5pt; }
         label.rr-h { font-weight: bold; margin-bottom: 6px; }
         label.rr-label, label.rr-title { font-weight: bold; }
         label.rr-value { font-size: 0.9em; opacity: 0.75; }
         label.rr-note { margin-top: 6px; }
         box.rr-item { padding: 8px 10px; border-radius: 8px; background: alpha(currentColor, 0.06); border-left: 3px solid @accent_bg_color; }
         box.rr-item.rr-crit { border-left-color: @error_color; }
         box.rr-item.rr-warn { border-left-color: @warning_color; }
         box.rr-item.rr-ok { border-left-color: @success_color; }
         progressbar.rr-ok > trough > progress { background-color: @success_color; }
         progressbar.rr-warn > trough > progress { background-color: @warning_color; }
         progressbar.rr-crit > trough > progress { background-color: @error_color; }
         progressbar.sampler-progress { min-height: 3px; padding: 0; }
         progressbar.sampler-progress > trough { min-height: 3px; margin: 0; border-radius: 0; }
         progressbar.sampler-progress > trough > progress { min-height: 3px; border-radius: 0; }",
    );
    if let Some(d) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&d, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
}

impl Workspace {
    /// Left sidebar in the palette's menu colours (`true`) or libadwaita's own grey (`false`).
    pub(crate) fn set_side_themed(&self, on: bool) {
        if on { self.root.add_css_class("cg-side-themed") } else { self.root.remove_css_class("cg-side-themed") }
    }

    pub(crate) fn side_themed(&self) -> bool {
        self.root.has_css_class("cg-side-themed")
    }

    pub(crate) fn pin_toggle_on(&self) -> bool {
        self.pinned.get()
    }

    pub fn new() -> Self {
        load_css();
        // Sidebar ----------------------------------------------------------------
        let side_stack = adw::ViewStack::new();
        // Non-homogeneous: the stack asks for the min width of the *visible* page, not the widest
        // hidden one (the Memory page's spin rows are ~357 px). Otherwise shrinking the sidebar
        // clips the row's right edge — the queue's ⋮ button vanished long before the minimum.
        side_stack.set_hhomogeneous(false);
        // Single, not None: GTK disables click activation entirely in NONE mode.
        let wf_list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).css_classes(["navigation-sidebar"]).build();
        let wf_scroller = gtk::ScrolledWindow::builder().child(&wf_list).vexpand(true).build();
        let search = gtk::SearchEntry::builder().placeholder_text("Search workflows").hexpand(true).build();
        let reload = gtk::Button::builder().icon_name("cg-view-refresh-symbolic").tooltip_text("Reload list").build();
        let wf_bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        wf_bar.set_margin_top(6);
        wf_bar.set_margin_bottom(6);
        wf_bar.set_margin_start(6);
        wf_bar.set_margin_end(6);
        wf_bar.append(&search);
        wf_bar.append(&reload);
        let wf_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        wf_page.append(&wf_bar);
        wf_page.append(&wf_scroller);
        // ponytail: client-side filter only; server-side search once lists get huge.
        // Folder tree: rows are "dir:<path>" folders or plain file paths; a row shows when
        // every ancestor folder is open. Searching flattens to matching files.
        let wf_open: Rc<RefCell<std::collections::HashSet<String>>> = Rc::default();
        {
            let q: Rc<RefCell<String>> = Rc::default();
            let (q2, open) = (q.clone(), wf_open.clone());
            wf_list.set_filter_func(move |row| {
                let name = row.widget_name();
                let q = q2.borrow();
                let (path, dir) = match name.strip_prefix("dir:") { Some(p) => (p, true), None => (name.as_str(), false) };
                if !q.is_empty() {
                    return !dir && row_title(row).to_lowercase().contains(q.as_str());
                }
                let open = open.borrow();
                let mut cur = String::new();
                let mut parts: Vec<&str> = path.split('/').collect();
                parts.pop();
                parts.iter().all(|p| {
                    if !cur.is_empty() { cur.push('/') }
                    cur.push_str(p);
                    open.contains(&cur)
                })
            });
            let list = wf_list.clone();
            search.connect_search_changed(move |e| {
                *q.borrow_mut() = e.text().to_lowercase();
                list.invalidate_filter();
            });
        }
        side_stack.add_titled_with_icon(&wf_page, Some("workflows"), "Workflows", "cg-folder-symbolic");
        let queue_list = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Multiple).activate_on_single_click(false).build();
        let q_scroller = gtk::ScrolledWindow::builder()
            .child(&queue_list)
            .vexpand(true)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .build();
        let interrupt = gtk::Button::builder().label("Interrupt").sensitive(false).build();
        interrupt.add_css_class("destructive-action");
        interrupt.set_tooltip_text(Some("Stop the prompt that is running now"));
        let q_clear = gtk::Button::builder().label("Clear queue").tooltip_text("Remove every pending prompt").sensitive(false).build();
        q_clear.add_css_class("cg-soft-red");
        {
            static CSS: std::sync::Once = std::sync::Once::new();
            CSS.call_once(|| {
                let css = gtk::CssProvider::new();
                css.load_from_string("button.cg-soft-red { background: alpha(#e5484d, 0.22); } button.cg-soft-red:hover { background: alpha(#e5484d, 0.34); } button.cg-soft-red:disabled { background: alpha(#e5484d, 0.10); } button.cg-qcount { min-width: 28px; padding-left: 8px; padding-right: 8px; background: alpha(currentColor, 0.06); color: alpha(currentColor, 0.7); font-weight: 600; }");
                if let Some(d) = gtk::gdk::Display::default() {
                    gtk::style_context_add_provider_for_display(&d, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
                }
            });
        }
        let q_reload = gtk::Button::builder().icon_name("cg-view-refresh-symbolic").tooltip_text("Reload queue").build();
        q_reload.add_css_class("flat");
        let q_bar = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        q_bar.set_margin_top(6);
        q_bar.set_margin_start(6);
        q_bar.set_margin_end(6);
        // Pending count: a number-only, non-clickable segment linked to Clear queue; Settings (QUEUE_COUNT) picks the side.
        q_clear.set_hexpand(true);
        let q_count = gtk::Button::builder().label("0").can_target(false).focusable(false).css_classes(["cg-qcount", "numeric"]).build();
        let q_pair = gtk::Box::builder().css_classes(["linked"]).hexpand(true).build();
        q_pair.append(&q_count);
        q_pair.append(&q_clear);
        q_bar.append(&q_pair);
        q_bar.append(&q_reload);
        // Filter tabs (`reference/Queue Logic.png`): All = running/pending + completed.
        let q_all = gtk::ToggleButton::builder().label("All").active(true).build();
        let q_done = gtk::ToggleButton::builder().label("Completed").group(&q_all).build();
        let q_tabs = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        q_tabs.add_css_class("linked");
        q_all.set_hexpand(true);
        q_done.set_hexpand(true);
        q_tabs.set_margin_bottom(6);
        q_tabs.append(&q_all);
        q_tabs.append(&q_done);
        let queue_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        // Button bar and tabs share one column, so the bar is exactly as wide as Completed | All.
        let q_head = gtk::Box::builder().orientation(gtk::Orientation::Vertical).halign(gtk::Align::Start).margin_start(6).margin_end(6).build();
        q_bar.set_margin_start(0);
        q_bar.set_margin_end(0);
        q_head.append(&q_bar);
        q_head.append(&q_tabs);
        // Reload sits in the bar (left/right of the pair) or, per QUEUE_RELOAD, out at the sidebar edge.
        let q_top = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        q_top.append(&q_head);
        queue_page.append(&q_top);
        queue_page.append(&q_scroller);
        side_stack.add_titled_with_icon(&queue_page, Some("queue"), "Queue", "cg-view-list-symbolic");
        // Nodes + MTB pages are added after the Workspace exists (they hold a clone of it).
        let side_stack_late = side_stack.clone();
        // Icon-only tabs, so the sidebar can narrow until the icons just touch.
        let switcher = gtk::Box::builder().spacing(0).halign(gtk::Align::Center).css_classes(["linked"]).build();
        let mut first: Option<gtk::ToggleButton> = None;
        for (name, icon, tip) in [
            ("workflows", "cg-folder-symbolic", "Workflows"),
            ("queue", "cg-view-list-symbolic", "Queue"),
            ("nodes", "cg-node-graph-symbolic", "Nodes"),
            ("media", "cg-folder-pictures-symbolic", "MTB"),
            ("memory", "cg-power-profile-performance-symbolic", "Memory"),
        ] {
            let b = gtk::ToggleButton::builder().icon_name(icon).tooltip_text(tip).build();
            match &first {
                Some(f) => b.set_group(Some(f)),
                None => {
                    b.set_active(true);
                    first = Some(b.clone());
                }
            }
            let st = side_stack.clone();
            b.connect_toggled(move |b| if b.is_active() { st.set_visible_child_name(name) });
            switcher.append(&b);
        }
        let side_tb = adw::ToolbarView::new();
        let side_head = adw::HeaderBar::builder().title_widget(&switcher).show_end_title_buttons(false).build();
        side_tb.add_top_bar(&side_head);
        // Pages differ in minimum width; External keeps the widest from propping the sidebar open.
        side_tb.set_content(Some(&gtk::ScrolledWindow::builder().child(&side_stack).hscrollbar_policy(gtk::PolicyType::External).vscrollbar_policy(gtk::PolicyType::Never).build()));

        // Canvas + log -----------------------------------------------------------
        let tabs = adw::TabView::new();
        tabs.set_vexpand(true);
        let tab_bar = adw::TabBar::new();
        tab_bar.set_view(Some(&tabs));
        tab_bar.set_autohide(false);
        tab_bar.set_expand_tabs(false);
        let canvas_pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
        canvas_pane.append(&tab_bar);
        let progress = gtk::ProgressBar::builder()
            .valign(gtk::Align::Start)
            .height_request(3)
            .hexpand(true)
            .visible(false)
            .build();
        progress.add_css_class("sampler-progress");
        canvas_pane.append(&progress);
        // Hidden sidebar: a thin translucent bar on the canvas' left edge, shown only while
        // the pointer is near it. It lives here (not over the whole window) so it spans
        // exactly the canvas: no crossing the workload tab row or the Log/Preview dock.
        let bar = gtk::Button::builder().tooltip_text("Show Sidebar").css_classes(["sidebar-reveal"]).halign(gtk::Align::Start).valign(gtk::Align::Fill).can_target(false).visible(false).build();
        let canvas_overlay = gtk::Overlay::new();
        canvas_overlay.set_child(Some(&tabs));
        canvas_overlay.add_overlay(&bar);
        let find = Rc::new(find::Find::new());
        canvas_overlay.add_overlay(&find.root);
        let d2 = Rc::new(d2preview::D2::new());
        d2.attach(&canvas_overlay);
        canvas_pane.append(&canvas_overlay);

        let log = gtk::TextView::builder()
            .editable(false)
            .monospace(true)
            .cursor_visible(false)
            .css_classes(["log-view"])
            .pixels_below_lines(1)
            .wrap_mode(gtk::WrapMode::WordChar)
            .top_margin(6).bottom_margin(6).left_margin(8).right_margin(8)
            .build();
        let log_scroller = gtk::ScrolledWindow::builder().child(&log).height_request(80).build();

        let preview = gtk::Picture::builder()
            .content_fit(gtk::ContentFit::Contain)
            .can_shrink(true)
            .hexpand(true)
            .vexpand(true)
            .build();
        let preview_caption = gtk::Label::builder().ellipsize(gtk::pango::EllipsizeMode::Middle).css_classes(["dim-label", "caption"]).visible(false).build();
        let preview_empty = gtk::Box::builder().orientation(gtk::Orientation::Horizontal).spacing(10).halign(gtk::Align::Center).valign(gtk::Align::Center).vexpand(true).css_classes(["dim-label"]).build();
        preview_empty.append(&gtk::Image::builder().icon_name("cg-image-x-generic-symbolic").pixel_size(32).build());
        let hint = gtk::Box::new(gtk::Orientation::Vertical, 2);
        hint.append(&gtk::Label::builder().label("No preview yet").xalign(0.0).css_classes(["heading"]).build());
        hint.append(&gtk::Label::builder().label("Images appear here while a prompt runs").xalign(0.0).css_classes(["caption"]).build());
        preview_empty.append(&hint);
        preview.set_visible(false);
        preview.set_margin_start(8);
        preview.set_margin_end(8);
        let preview_page = gtk::Box::new(gtk::Orientation::Vertical, 4);
        preview_page.set_margin_top(6);
        preview_page.set_margin_bottom(6);
        preview_page.append(&preview_empty);
        preview_page.append(&preview);
        preview_page.append(&preview_caption);

        let bottom = adw::ViewStack::new();
        bottom.add_titled_with_icon(&log_scroller, Some("log"), "Log", "cg-utilities-terminal-symbolic");
        bottom.add_titled_with_icon(&preview_page, Some("preview"), "Preview", "cg-image-x-generic-symbolic");
        // Slim pill tabs (icon + label inline) instead of the tall icon-over-label switcher.
        let dock_tab = |icon: &str, label: &str| {
            let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
            row.append(&gtk::Image::from_icon_name(icon));
            row.append(&gtk::Label::new(Some(label)));
            gtk::ToggleButton::builder().css_classes(["flat", "dock-tab"]).child(&row).build()
        };
        let log_tab = dock_tab("cg-utilities-terminal-symbolic", "Log");
        let prev_tab = dock_tab("cg-image-x-generic-symbolic", "Preview");
        prev_tab.set_group(Some(&log_tab));
        log_tab.set_active(true);
        let clear_log = gtk::Button::builder().icon_name("cg-edit-clear-all-symbolic").tooltip_text("Clear log").css_classes(["flat"]).build();
        {
            let (b, c) = (bottom.clone(), clear_log.clone());
            let (lt, pt) = (log_tab.clone(), prev_tab.clone());
            bottom.connect_visible_child_name_notify(move |s| {
                let preview = s.visible_child_name().as_deref() == Some("preview");
                (if preview { &pt } else { &lt }).set_active(true);
                c.set_visible(!preview);
                let _ = &b;
            });
            let b = bottom.clone();
            log_tab.connect_toggled(move |t| if t.is_active() { b.set_visible_child_name("log") });
            let b = bottom.clone();
            prev_tab.connect_toggled(move |t| if t.is_active() { b.set_visible_child_name("preview") });
            let log = log.clone();
            clear_log.connect_clicked(move |_| log.buffer().set_text(""));
        }
        let bottom_switcher = gtk::Box::builder().spacing(4).build();
        bottom_switcher.append(&log_tab);
        bottom_switcher.append(&prev_tab);
        // Collapse strip: hides the whole Log/Preview dock (and gives the canvas the space).
        let collapse = gtk::ToggleButton::builder()
            .icon_name("cg-pan-down-symbolic")
            .tooltip_text("Hide Log & Preview")
            .css_classes(["flat"])
            .build();
        let gap = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        gap.set_hexpand(true);
        let bottom_bar = gtk::Box::new(gtk::Orientation::Horizontal, 4);
        bottom_bar.add_css_class("dock-bar");
        bottom_bar.append(&bottom_switcher);
        bottom_bar.append(&gap);
        let link_btn = gtk::Button::builder().icon_name("cg-insert-link-symbolic").tooltip_text("Link render mode").css_classes(["flat"]).build();
        let map_btn = gtk::ToggleButton::builder().icon_name("cg-minimap-symbolic").tooltip_text("Minimap (Alt+Shift+M)").css_classes(["flat"]).build();
        MAP_BTN.with(|b| *b.borrow_mut() = Some(map_btn.clone()));
        bottom_bar.append(&map_btn);
        bottom_bar.append(&clear_log);
        bottom_bar.append(&link_btn);
        bottom_bar.append(&collapse);
        settings::register_link_button(&link_btn, &collapse);
        collapse.connect_toggled(|_| settings::link_refresh());
        let bottom_page = gtk::Box::new(gtk::Orientation::Vertical, 0);
        bottom_page.append(&bottom_bar);
        bottom_page.append(&bottom);

        let paned = gtk::Paned::builder()
            .orientation(gtk::Orientation::Vertical)
            .start_child(&canvas_pane)
            .end_child(&bottom_page)
            .resize_end_child(false)
            .shrink_end_child(false)
            .vexpand(true)
            .build();
        paned.set_position(520);
        {
            let (bs, bp, b, paned, bottom2) = (bottom_switcher.clone(), bottom_page.clone(), collapse.clone(), paned.clone(), bottom.clone());
            let saved = Rc::new(std::cell::Cell::new(520));
            collapse.connect_toggled(move |btn| {
                let show = !btn.is_active();
                // The bar itself stays: it is the only way back (`reference/Toggle Bottom Panel.png`).
                bs.set_visible(show);
                bottom2.set_visible(show);
                bp.set_visible(true);
                if show {
                    paned.set_position(saved.get());
                    b.set_icon_name("cg-pan-down-symbolic");
                    b.set_tooltip_text(Some("Hide Log & Preview"));
                } else {
                    let p = paned.position();
                    if p > 40 {
                        saved.set(p);
                    }
                    paned.set_position(i32::MAX / 2);
                    b.set_icon_name("cg-pan-up-symbolic");
                    b.set_tooltip_text(Some("Show Log & Preview"));
                }
            });
        }

        // Header -----------------------------------------------------------------
        let title = adw::WindowTitle::new("Comfy-GNOME", "Not connected");
        let header = adw::HeaderBar::builder().title_widget(&title).show_start_title_buttons(false).build();
        let toggle = gtk::ToggleButton::builder().icon_name("cg-sidebar-show-symbolic").active(true).tooltip_text("Toggle Sidebar").build();
        let reset = gtk::Button::builder().icon_name("cg-zoom-original-symbolic").tooltip_text("Reset View").build();
        let fit = gtk::Button::builder().icon_name("cg-zoom-fit-best-symbolic").tooltip_text("Fit All Nodes").build();
        let run = gtk::Button::builder()
            .icon_name("cg-media-playback-start-symbolic")
            .tooltip_text("Queue Prompt (Ctrl+Enter)")
            .css_classes(["suggested-action"])
            .build();
        // Web parity (`reference/Top Bar.png`): red X directly right of Run cancels the
        // current execution; insensitive when nothing is running.
        let stop = gtk::Button::builder()
            .icon_name("cg-process-stop-symbolic")
            .tooltip_text("Cancel current run (Ctrl+Alt+Enter)")
            .css_classes(["destructive-action"])
            .sensitive(false)
            .build();
        // Batch count sits left of Run, like the web action bar.
        let count = gtk::SpinButton::with_range(1.0, 100.0, 1.0);
        count.set_numeric(true);
        count.set_digits(0);
        count.set_width_chars(2);
        // Arrows move by a quarter step (typed values are whole), so `value-changed` can tell an
        // arrow press from typing and apply `settings::batch_step` (ComfyUI doubles/halves).
        count.adjustment().set_step_increment(0.25);
        count.adjustment().set_page_increment(0.25);
        count.connect_value_changed(|c| {
            let v = c.value();
            if v.fract() != 0.0 {
                let prev = v.round();
                // Shift + arrow (click or key): always ±1, whatever the arrow mode.
                let next = if tabmenu::shift_down() { prev + if v > prev { 1.0 } else { -1.0 } } else { settings::batch_step(prev, v > prev) };
                c.set_value(next.clamp(1.0, 100.0));
            }
        });
        {
            // GTK binds Up/Down only without modifiers: Shift+Up/Down = ±1 here.
            let k = gtk::EventControllerKey::new();
            k.set_propagation_phase(gtk::PropagationPhase::Capture);
            let c = count.clone();
            k.connect_key_pressed(move |_, key, _, m| {
                let d = match key { gtk::gdk::Key::Up | gtk::gdk::Key::KP_Up => 1.0, gtk::gdk::Key::Down | gtk::gdk::Key::KP_Down => -1.0, _ => return glib::Propagation::Proceed };
                if !m.contains(gtk::gdk::ModifierType::SHIFT_MASK) { return glib::Propagation::Proceed }
                c.update();
                c.set_value((c.value().round() + d).clamp(1.0, 100.0));
                glib::Propagation::Stop
            });
            count.add_controller(k);
        }
        count.set_tooltip_text(Some("Batch count — copies of this prompt queued per Run\nShift+arrow: ±1 · Right-click: arrow mode"));
        let lora = gtk::Button::builder().icon_name("cg-application-x-addon-symbolic").tooltip_text("LoRA Manager").build();
        header.pack_start(&toggle);
        let head_gap = gtk::Box::builder().width_request(40).visible(false).build();
        header.pack_start(&head_gap);
        let open_wf = gtk::Button::builder().icon_name("cg-document-open-symbolic").tooltip_text("Open Workflow (Ctrl+O)").build();
        let new_wf = gtk::Button::builder().icon_name("cg-document-new-symbolic").tooltip_text("New Workflow (Ctrl+N)").build();
        header.pack_start(&new_wf);
        header.pack_start(&open_wf);
        let back = gtk::Button::builder().icon_name("cg-go-previous-symbolic").tooltip_text("Leave subgraph").visible(false).build();
        let crumbs = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        let tmpl = gtk::Button::builder().icon_name("cg-folder-templates-symbolic").tooltip_text("Templates").build();
        let gear = gtk::Button::builder().icon_name("cg-emblem-system-symbolic").tooltip_text("Settings (Ctrl+,)").build();
        header.pack_start(&back);
        header.pack_start(&crumbs);
        header.pack_start(&tmpl);
        header.pack_start(&lora);
        header.pack_start(&gear);
        // Fixed width: the readout changes every second and would otherwise shove the
        // toolbar buttons around under the pointer.
        let monitor = gtk::Label::builder().width_chars(17).xalign(0.0).build();
        let mon_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        mon_box.append(&gtk::Image::from_icon_name("cg-power-profile-performance-symbolic"));
        mon_box.append(&monitor);
        let mon_btn = gtk::MenuButton::builder().child(&mon_box).always_show_arrow(false).tooltip_text("Backend system monitor (DaSiWa nodes)").build();
        let mon_pop = gtk::Popover::new();
        let mon_detail = gtk::Label::builder().xalign(0.0).wrap(true).build();
        let mon_free = gtk::Button::with_label("Free memory (unload models)");
        let mon_col = gtk::Box::new(gtk::Orientation::Vertical, 8);
        mon_col.append(&mon_detail);
        mon_col.append(&mon_free);
        mon_pop.set_child(Some(&mon_col));
        mon_btn.set_popover(Some(&mon_pop));
        mon_btn.set_visible(false);
        // Right-hand properties panel (`reference/Toggle Properties Panel/`): hidden by
        // default, its own header toggle, pinned so the canvas gives it room instead of
        // sliding under it.
        let panel_toggle = gtk::ToggleButton::builder()
            .icon_name("cg-lucide-panel-right-symbolic")
            .tooltip_text("Toggle Properties Panel")
            .build();
        header.pack_end(&panel_toggle);
        header.pack_end(&run);
        header.pack_end(&stop);
        header.pack_end(&count);
        // Optional mode switch for the arrows (Settings → Comfy-GNOME → Queue & batch).
        let batch_btn = gtk::MenuButton::builder().visible(false).css_classes(["flat"]).tooltip_text("Batch count arrow mode").build();
        header.pack_end(&batch_btn);
        let save = gtk::Button::builder().icon_name("cg-document-save-symbolic").tooltip_text("Save Workflow (Ctrl+S)").build();
        header.pack_end(&save);
        header.pack_end(&fit);
        header.pack_end(&reset);
        header.pack_end(&mon_btn);

        let content_tb = adw::ToolbarView::new();
        content_tb.add_top_bar(&header);
        content_tb.set_content(Some(&paned));

        // Drag handle on the sidebar's edge (the web sidebar is resizable). The split view
        // only sizes by fraction within [min, max], so a drag pins both to the new width.
        let handle = gtk::Box::builder().width_request(6).cursor(&gtk::gdk::Cursor::from_name("col-resize", None).unwrap()).build();
        handle.add_css_class("sidebar-handle");
        let side_box = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        side_box.add_css_class("cg-side");
        side_tb.set_hexpand(true);
        side_box.append(&side_tb);
        side_box.append(&handle);
        // Size classes: the sidebar squeezes its padding/fonts in steps as it narrows. Steps
        // carry 12 px of hysteresis, so a width hovering on a threshold does not flap between
        // the two layouts (which reads as jitter while dragging).
        // A zero-height strip reports the width; a per-frame check kept the frame clock running.
        let probe = gtk::DrawingArea::builder().hexpand(true).height_request(0).can_target(false).build();
        side_tb.add_bottom_bar(&probe);
        let (r1, r2, s1, bx) = (reload.clone(), q_reload.clone(), search.clone(), side_box.downgrade());
        probe.connect_resize(move |_, w, _| {
            let (r1, r2, s1, bx) = (r1.clone(), r2.clone(), s1.clone(), bx.clone());
            // Not from inside the size allocation that reports it.
            glib::idle_add_local_once(move || {
                let Some(b) = bx.upgrade() else { return };
                let at = |c: &str, lo: i32| if b.has_css_class(c) { w < lo + 12 } else { w < lo };
                for (c, lo) in [("side-s", 300), ("side-xs", 230)] {
                    if at(c, lo) { b.add_css_class(c) } else { b.remove_css_class(c) }
                }
                // The least useful controls give way first; the search field is unusable
                // once the bar is a rail, so it goes last (below the compact classes).
                r1.set_visible(w >= 230);
                r2.set_visible(w >= 230);
                s1.set_visible(w >= 200);
            });
        });
        let panel = panel::build();
        let split = adw::OverlaySplitView::builder()
            .sidebar(&side_box)
            .content(&content_tb)
            // Four stacked pages need ~270 px for the switcher to stay clickable. The
            // default max (280sp) froze the sidebar at one width; raise it so the panel
            // grows with the window and MTB/Queue/Workflows get the extra rows/columns.
            .min_sidebar_width(160.0)
            .max_sidebar_width(620.0)
            .sidebar_width_fraction(0.34)
            .build();
        toggle.bind_property("active", &split, "show-sidebar").bidirectional().sync_create().build();
        // Pinned toggle: a floating copy slot in the corner; spacers keep the bars' content clear of it.
        let pin_overlay = gtk::Overlay::new();
        pin_overlay.set_child(Some(&split));
        let side_gap = gtk::Box::builder().width_request(40).visible(false).build();
        side_head.pack_start(&side_gap);
        let corner = gtk::ToggleButton::builder()
            .icon_name("cg-sidebar-show-symbolic")
            .tooltip_text("Toggle Sidebar")
            .halign(gtk::Align::Start)
            .valign(gtk::Align::Start)
            .margin_start(8)
            .margin_top(7)
            .visible(false)
            .css_classes(["circular"])
            .build();
        toggle.bind_property("active", &corner, "active").bidirectional().sync_create().build();
        settings::register_corner(&corner);
        pin_overlay.add_overlay(&corner);
        let pinned: Rc<std::cell::Cell<bool>> = Rc::default();
        let gaps = {
            let (hg, sg, sp, pn) = (head_gap.clone(), side_gap.clone(), split.clone(), pinned.clone());
            Rc::new(move || {
                sg.set_visible(pn.get());
                hg.set_visible(pn.get() && !sp.shows_sidebar());
            })
        };
        let queue_ui: Rc<dyn Fn()> = {
            let (tabs, all, done, qc, bb, bar, clr) = (q_tabs.clone(), q_all.clone(), q_done.clone(), q_count.clone(), batch_btn.clone(), q_pair.clone(), q_clear.clone());
            let (qbar, qtop, rl) = (q_bar.clone(), q_top.clone(), q_reload.clone());
            Rc::new(move || {
                let [first, _, side, reload] = settings::queue_cfg();
                let edge = reload == "edge";
                let home: &gtk::Box = if edge { &qtop } else { &qbar };
                if rl.parent().as_ref() != Some(home.upcast_ref()) {
                    rl.unparent();
                    home.append(&rl);
                }
                if !edge {
                    qbar.reorder_child_after(&rl, if reload == "left" { None } else { Some(&bar) });
                }
                // At the edge the pair spans the full tab width; reload lines up with it on the far side.
                rl.set_hexpand(edge);
                rl.set_halign(if edge { gtk::Align::End } else { gtk::Align::Fill });
                rl.set_valign(if edge { gtk::Align::Start } else { gtk::Align::Fill });
                rl.set_margin_top(if edge { 6 } else { 0 });
                rl.set_margin_end(if edge { 6 } else { 0 });
                if first == "done" {
                    tabs.reorder_child_after(&all, Some(&done));
                } else {
                    tabs.reorder_child_after(&done, Some(&all));
                }
                qc.set_visible(side != "off");
                if side == "after" {
                    bar.reorder_child_after(&qc, Some(&clr));
                } else {
                    bar.reorder_child_after(&clr, Some(&qc));
                }
                let (mode, n) = settings::batch_mode();
                bb.set_label(&match mode.as_str() {
                    "step" => format!("+{n}"),
                    "odd" => "odd".to_owned(),
                    _ => "×2".to_owned(),
                });
                bb.set_visible(settings::batch_button());
            })
        };
        let pin_toggle: Rc<dyn Fn(bool)> = {
            let (tg, c, pn, g) = (toggle.clone(), corner.clone(), pinned.clone(), gaps.clone());
            Rc::new(move |on| {
                pn.set(on);
                tg.set_visible(!on);
                c.set_visible(on);
                g();
            })
        };
        split.connect_show_sidebar_notify(move |_| gaps());
        let panel_split = adw::OverlaySplitView::builder()
            .content(&pin_overlay)
            .sidebar(&panel.root)
            .sidebar_position(gtk::PackType::End)
            .min_sidebar_width(300.0)
            .max_sidebar_width(620.0)
            .sidebar_width_fraction(0.40)
            .pin_sidebar(true)
            .show_sidebar(false)
            .enable_hide_gesture(false)
            .enable_show_gesture(false)
            .build();
        panel_toggle
            .bind_property("active", &panel_split, "show-sidebar")
            .bidirectional()
            .sync_create()
            .build();
        {
            let ps = panel_split.clone();
            panel.close.connect_clicked(move |_| ps.set_show_sidebar(false));
        }
        {
            let drag = gtk::GestureDrag::new();
            let (sp2, tg, hd) = (split.clone(), toggle.clone(), handle.clone());
            drag.connect_drag_update(move |g, dx, _| {
                // Pointer x in split coordinates (the handle itself moves while resizing, so a
                // plain `dx` would feed back on itself).
                let Some((sx, sy)) = g.start_point() else { return };
                let Some(p) = hd.compute_point(&sp2, &gtk::graphene::Point::new((sx + dx) as f32, sy as f32)) else { return };
                let w = p.x() as f64 + 3.0;
                // Narrowest width: the switching tabs still clickable. Dragging well past it
                // hides the sidebar; anywhere above it the bar follows the pointer.
                let min_w = 160.0;
                if w < min_w - 40.0 {
                    tg.set_active(false);
                    return;
                }
                // One property write per motion event (three min/max writes re-laid the
                // split on every pixel and made the drag choppy).
                let total = sp2.width().max(1) as f64;
                sp2.set_sidebar_width_fraction((w.clamp(min_w, 900.0) / total).clamp(0.0, 1.0));
            });
            handle.add_controller(drag);
        }

        // Shown only while the pointer is near the bar; clicking it brings the sidebar back.
        let motion = gtk::EventControllerMotion::new();
        motion.set_propagation_phase(gtk::PropagationPhase::Capture);
        let (b, sp) = (bar.clone(), split.clone());
        motion.connect_motion(move |_, x, _| {
            let near = !sp.shows_sidebar() && x < 36.0;
            b.set_can_target(near);
            if near { b.add_css_class("near") } else { b.remove_css_class("near") }
        });
        let b = bar.clone();
        motion.connect_leave(move |_| {
            b.set_can_target(false);
            b.remove_css_class("near");
        });
        canvas_overlay.add_controller(motion);
        {
            // Extension DOM widgets: the implant page sits over the canvas, taking the pointer
            // only over its own elements.
            crate::implant::attach(&canvas_overlay);
            let m = gtk::EventControllerMotion::new();
            m.set_propagation_phase(gtk::PropagationPhase::Capture);
            m.connect_motion(|c, x, y| crate::implant::pointer(x, y, c.current_event_state().contains(gtk::gdk::ModifierType::BUTTON1_MASK)));
            m.connect_enter(|_, x, y| crate::implant::pointer(x, y, false));
            canvas_overlay.add_controller(m);
            let c = gtk::GestureClick::builder().button(0).propagation_phase(gtk::PropagationPhase::Capture).build();
            c.connect_pressed(|_, _, _, _| crate::implant::outside_click());
            tabs.add_controller(c); // not an ancestor of the page: sees canvas presses only
        }
        {
            let tg = toggle.clone();
            bar.connect_clicked(move |_| tg.set_active(true));
            let b = bar.clone();
            split.connect_show_sidebar_notify(move |sp| {
                b.set_visible(!sp.shows_sidebar());
                b.set_can_target(false);
                b.remove_css_class("near");
            });
            bar.set_visible(!split.shows_sidebar());
        }

        let ws = Self {
            root: panel_split.clone().upcast(),
            title,
            log,
            proc: Rc::default(),
            launch: Rc::default(),
            client: Rc::default(),
            registry: Rc::default(),
            tabs,
            docs: Rc::default(),
            wf_list,
            wf_open,
            files: Rc::default(),
            crumbs,
            back,
            queue_list,
            queue_key: Rc::default(),
            queue_rows: Rc::default(),
            live_ids: Rc::default(),
            queue_due: Rc::default(),
            q_anchor: Rc::default(),
            history: Rc::default(),
            queue_done: Rc::default(),
            q_clear: q_clear.clone(),
            q_count: q_count.clone(),
            queue_ui,
            thumbs: Rc::default(),
            thumb_busy: Rc::default(),
            preview_items: Rc::default(),
            monitor,
            monitor_detail: mon_detail.clone(),
            monitor_btn: mon_btn.clone(),
            mem: Default::default(),
            run_watch: Default::default(),
            preview,
            preview_caption,
            preview_empty,
            count: count.clone(),
            job_wf: Rc::default(),
            bottom,
            run_doc: Rc::default(),
            find,
            d2: d2.clone(),
            bookmarks: Rc::default(),
            temp_seq: Rc::default(),
            online: Rc::default(),
            snap: Rc::default(),
            settle: Rc::default(),
            last_edit: Rc::default(),
            root_dir: Rc::default(),
            media: Rc::default(),
            collapse: collapse.clone(),
            link_mode: Rc::new(std::cell::Cell::new(2)),
            last_link: Rc::new(std::cell::Cell::new(2)),
            preview_method: Rc::new(RefCell::new("default".into())),
            progress: progress.clone(),
            interrupt_btn: interrupt.clone(),
            stop_btn: stop.clone(),
            persist: Rc::new(std::cell::Cell::new(true)),
            restoring: Rc::default(),
            session_queued: Rc::default(),
            session_busy: Rc::default(),
            panel,
            panel_split,
            pin_toggle,
            pinned,
        };
        {
            // Middle-drag pans even when the pointer is over an extension page element (which
            // gets the press and would otherwise swallow it): capture on the ancestor.
            let drag = gtk::GestureDrag::builder().button(gtk::gdk::BUTTON_MIDDLE).propagation_phase(gtk::PropagationPhase::Capture).build();
            let start = Rc::new(Cell::new(None));
            let (me, st) = (ws.clone(), start.clone());
            drag.connect_drag_begin(move |_, _, _| st.set(me.active_canvas().map(|c| c.view())));
            let me = ws.clone();
            drag.connect_drag_update(move |_, dx, dy| {
                if let (Some((z, (ox, oy))), Some(c)) = (start.get(), me.active_canvas()) {
                    c.set_view(z, (ox + dx, oy + dy));
                }
            });
            canvas_overlay.add_controller(drag);
        }
        {
            // D2 Progress Preview: a finished output opens in the lightbox (the extension's D2Lightbox).
            let me = ws.clone();
            let click = gtk::GestureClick::new();
            click.connect_released(move |_, _, _, _| {
                let items = me.d2.items.borrow().clone();
                me.show_lightbox(&items, 0);
            });
            d2.picture().add_controller(click);
        }
        {
            let me = ws.clone();
            glib::timeout_add_local(Duration::from_millis(100), move || {
                if me.panel_split.shows_sidebar() {
                    me.panel.sync(&me);
                }
                glib::ControlFlow::Continue
            });
        }
        {
            let me = ws.clone();
            link_btn.connect_clicked(move |b| me.link_button_clicked(b));
            let me = ws.clone();
            run.connect_clicked(move |_| me.queue_prompt(tabmenu::shift_down()));
            let me = ws.clone();
            save.connect_clicked(move |_| me.save_active());
        }
        {
            let me = ws.clone();
            mon_free.connect_clicked(move |_| me.free_vram());
            let me = ws.clone();
            open_wf.connect_clicked(move |_| me.open_file_dialog());
            let me = ws.clone();
            new_wf.connect_clicked(move |_| me.new_workflow());
            let me = ws.clone();
            tmpl.connect_clicked(move |_| me.open_templates());
            let me = ws.clone();
            gear.connect_clicked(move |_| me.open_settings());
            let me = ws.clone();
            lora.connect_clicked(move |_| me.open_lora_manager());
            let me = ws.clone();
            fit.connect_clicked(move |_| {
                if let Some(c) = me.active_canvas() {
                    c.fit_view();
                }
            });
            let me = ws.clone();
            reset.connect_clicked(move |_| {
                if let Some(c) = me.active_canvas() {
                    c.reset_view();
                }
            });
            // Right-click the batch count: pick the arrow mode (same settings as the batch button).
            let me = ws.clone();
            let rc = gtk::GestureClick::builder().button(3).propagation_phase(gtk::PropagationPhase::Capture).build();
            rc.connect_pressed(move |g, _, x, y| {
                g.set_state(gtk::EventSequenceState::Claimed);
                let (mode, n) = settings::batch_mode();
                let entries = [("double", 1.0, "Double / halve"), ("step", 1.0, "Step by 1"), ("step", 2.0, "Step by 2"), ("odd", 1.0, "Odd (1, 3, 5…)")]
                    .into_iter()
                    .map(|(m, by, label)| {
                        let on = mode == m && (m != "step" || n == by);
                        let me2 = me.clone();
                        item_i(if on { "cg-lucide-check-symbolic" } else { "" }, label, true, move || me2.set_batch(m, by))
                    })
                    .collect();
                me.show_menu(&me.count, x, y, entries);
            });
            ws.count.add_controller(rc);
            // Popover is rebuilt on every open, so it always shows the current setting.
            let me = ws.clone();
            batch_btn.set_create_popup_func(move |b| {
                let (mode, n) = settings::batch_mode();
                let pop = gtk::Popover::new();
                let col = gtk::Box::new(gtk::Orientation::Vertical, 4);
                let spin = gtk::SpinButton::with_range(1.0, 99.0, 1.0);
                spin.set_value(n);
                let mut first: Option<gtk::CheckButton> = None;
                for (m, label) in [("double", "Double / halve"), ("step", "Step by"), ("odd", "Odd (1, 3, 5…)")] {
                    let cb = gtk::CheckButton::with_label(label);
                    cb.set_group(first.as_ref());
                    first.get_or_insert_with(|| cb.clone());
                    cb.set_active(mode == m);
                    let (me2, spin2) = (me.clone(), spin.clone());
                    cb.connect_toggled(move |c| if c.is_active() { me2.set_batch(m, spin2.value()) });
                    if m == "step" {
                        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
                        row.append(&cb);
                        row.append(&spin);
                        col.append(&row);
                    } else {
                        col.append(&cb);
                    }
                }
                let me = me.clone();
                spin.connect_value_changed(move |sp| if settings::batch_mode().0 == "step" { me.set_batch("step", sp.value()) });
                pop.set_child(Some(&col));
                b.set_popover(Some(&pop));
            });
            let me = ws.clone();
            ws.queue_list.connect_map(move |l| {
                // The list's scroller exists once it is on screen; hooked up on the first map.
                let Some(sw) = l.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>() else { return };
                if sw.has_css_class("queue-scroll") {
                    return;
                }
                sw.add_css_class("queue-scroll");
                let me = me.clone();
                sw.vadjustment().connect_value_changed(move |a| {
                    if a.value() > 0.0 && a.value() + 2.0 * a.page_size() > a.upper() {
                        me.more_runs();
                    }
                });
            });
            let me = ws.clone();
            q_reload.connect_clicked(move |_| {
                me.load_history();
                me.refresh_queue();
            });
            let me = ws.clone();
            q_clear.connect_clicked(move |_| {
                let Some(c) = me.client.borrow().clone() else { return };
                let me2 = me.clone();
                me.append_log("[queue] clear");
                glib::spawn_future_local(async move {
                    match gio::spawn_blocking(move || c.clear_queue()).await {
                        Ok(Ok(())) => me2.refresh_queue(),
                        Ok(Err(e)) => me2.append_log(&format!("[queue] {e}")),
                        Err(_) => {}
                    }
                });
            });
            q_all.add_css_class("accent");
            for (btn, done) in [(&q_all, false), (&q_done, true)] {
                let me = ws.clone();
                let (a, d) = (q_all.clone(), q_done.clone());
                btn.connect_toggled(move |b| {
                    if !b.is_active() {
                        return;
                    }
                    me.queue_done.set(done);
                    // The linked-toggle background does not always repaint on X11; make the
                    // active tab explicit instead of trusting the theme's checked style.
                    for (t, on) in [(&a, !done), (&d, done)] {
                        if on {
                            t.add_css_class("accent");
                        } else {
                            t.remove_css_class("accent");
                        }
                    }
                    me.append_log(&format!("[queue] showing {}", if done { "completed" } else { "all" }));
                    me.refresh_queue();
                });
            }
            let me = ws.clone();
            reload.connect_clicked(move |_| me.refresh_workflows());
            let me = ws.clone();
            let click = gtk::GestureClick::new();
            click.connect_released(move |_, _, _, _| {
                let items = me.preview_items.borrow().clone();
                me.show_lightbox(&items, 0);
            });
            ws.preview.add_controller(click);
            let me = ws.clone();
            let menu = gtk::GestureClick::builder().button(gtk::gdk::BUTTON_SECONDARY).build();
            menu.connect_pressed(move |g, _, x, y| {
                g.set_state(gtk::EventSequenceState::Claimed);
                let Some(tex) = me.preview.paintable().and_downcast::<gtk::gdk::Texture>() else { return };
                let mut e = vec![item_i("cg-edit-copy-symbolic", "Copy Image", true, { let me = me.clone(); move || me.copy_texture(&tex) })];
                let items = me.preview_items.borrow().clone();
                if !items.is_empty() {
                    let me2 = me.clone();
                    e.push(item_i("cg-zoom-in-symbolic", "Open Image at Full Size", true, move || me2.show_lightbox(&items, 0)));
                }
                me.show_menu(&me.preview, x, y, e);
            });
            ws.preview.add_controller(menu);
            let me = ws.clone();
            ws.preview.add_controller(ws.picture_source(move |_, _| {
                // A live frame has no file yet.
                let (name, q) = me.preview_items.borrow().first().cloned()?;
                Some((pictures::Dragged { name, query: Some(q), ..Default::default() }, me.preview.paintable()))
            }));
            let me = ws.clone();
            interrupt.connect_clicked(move |_| me.interrupt());
            let me = ws.clone();
            stop.connect_clicked(move |_| me.interrupt());
            let me = ws.clone();
            let keys = gtk::ShortcutController::new();
            let me2 = ws.clone();
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Control>f"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    me2.open_find();
                    gtk::glib::Propagation::Stop
                })),
            ));
            ws.setup_find();
            let me2 = ws.clone();
            canvas::widgets::set_find(Rc::new(move || me2.open_find()));
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Control>comma"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    me.open_settings();
                    gtk::glib::Propagation::Stop
                })),
            ));
            if let Some(b) = MAP_BTN.with(|b| b.borrow().clone()) {
                let me = ws.clone();
                b.connect_toggled(move |b| {
                    if b.is_active() != canvas::minimap_on() {
                        me.toggle_minimap();
                    }
                });
            }
            let me = ws.clone();
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Alt><Shift>m"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    me.toggle_minimap();
                    gtk::glib::Propagation::Stop
                })),
            ));
            let me = ws.clone();
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Control>Return"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    me.queue_prompt(false);
                    gtk::glib::Propagation::Stop
                })),
            ));
            let me = ws.clone();
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Control><Shift>Return"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    me.queue_prompt(true);
                    gtk::glib::Propagation::Stop
                })),
            ));
            let me = ws.clone();
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Control><Alt>Return"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    me.interrupt();
                    gtk::glib::Propagation::Stop
                })),
            ));
            let me = ws.clone();
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("period"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    if let Some(d) = me.active_doc() { d.borrow().canvas.fit_view(); }
                    gtk::glib::Propagation::Stop
                })),
            ));
            let me = ws.clone();
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("Escape"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    if let Some(d) = me.active_doc() { if d.borrow_mut().path.pop().is_some() { me.render_doc(&d); } }
                    gtk::glib::Propagation::Stop
                })),
            ));
            let me = ws.clone();
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Alt>c"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    me.with_selection(|ws, d, ids| ws.collapse(d, ids));
                    gtk::glib::Propagation::Stop
                })),
            ));
            let me = ws.clone();
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Control>s"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    me.save_active();
                    gtk::glib::Propagation::Stop
                })),
            ));
            let me = ws.clone();
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Control>n"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    me.new_workflow();
                    gtk::glib::Propagation::Stop
                })),
            ));
            let me = ws.clone();
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Control>o"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    me.open_file_dialog();
                    gtk::glib::Propagation::Stop
                })),
            ));
            let me = ws.clone();
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Control>w"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    me.close_active();
                    gtk::glib::Propagation::Stop
                })),
            ));
            let me = ws.clone();
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("Delete"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    let group = me.active_doc().and_then(|d| d.borrow().canvas.selected_group().map(|g| (d.clone(), g)));
                    if let Some((d, g)) = group {
                        me.delete_group(&d, g);
                        return gtk::glib::Propagation::Stop;
                    }
                    me.with_selection(|ws, d, ids| ws.delete_nodes(d, ids));
                    gtk::glib::Propagation::Stop
                })),
            ));
            let me = ws.clone();
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Control>b"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    me.with_selection(|ws, d, ids| ws.bypass(d, ids));
                    gtk::glib::Propagation::Stop
                })),
            ));
            let me = ws.clone();
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Control>m"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    me.with_selection(|ws, d, ids| ws.mute(d, ids));
                    gtk::glib::Propagation::Stop
                })),
            ));
            let me = ws.clone();
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Control>d"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    me.with_selection(|ws, d, ids| ws.duplicate_nodes(d, ids));
                    gtk::glib::Propagation::Stop
                })),
            ));
            let me = ws.clone();
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Control>a"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    // While a text field has focus Ctrl+A belongs to the text, not the canvas.
                    if !me.typing() {
                        if let Some(d) = me.active_doc() {
                            me.select_all(&d);
                        }
                    }
                    gtk::glib::Propagation::Stop
                })),
            ));
            for (trigger, paste) in [("<Control>c", false), ("<Control>v", true)] {
                let me = ws.clone();
                keys.add_shortcut(gtk::Shortcut::new(
                    gtk::ShortcutTrigger::parse_string(trigger),
                    Some(gtk::CallbackAction::new(move |_, _| {
                        // Text fields keep their own copy/paste.
                        if me.typing() {
                            return gtk::glib::Propagation::Proceed;
                        }
                        let Some(d) = me.active_doc() else { return gtk::glib::Propagation::Proceed };
                        if paste && me.clipboard_has_image() {
                            me.paste_image(&d, None, None);
                        } else if paste {
                            me.paste(&d, None);
                        } else {
                            me.copy(&d);
                        }
                        gtk::glib::Propagation::Stop
                    })),
                ));
            }
            let me = ws.clone();
            keys.add_shortcut(gtk::Shortcut::new(
                gtk::ShortcutTrigger::parse_string("<Control>g"),
                Some(gtk::CallbackAction::new(move |_, _| {
                    me.with_selection(|ws, d, ids| ws.add_group(d, ids, None));
                    gtk::glib::Propagation::Stop
                })),
            ));
            for (trigger, redo) in [("<Control>z", false), ("<Control><Shift>z", true), ("<Control>y", true)] {
                let me = ws.clone();
                keys.add_shortcut(gtk::Shortcut::new(
                    gtk::ShortcutTrigger::parse_string(trigger),
                    Some(gtk::CallbackAction::new(move |_, _| {
                        if std::env::var_os("CG_UNDO_DEBUG").is_some() {
                            let f = me.root.root().and_downcast::<gtk::Window>().and_then(|w| gtk::prelude::GtkWindowExt::focus(&w));
                            eprintln!("[undo] key redo={redo} focus={:?}", f.map(|f| f.type_().name()));
                        }
                        if me.typing() {
                            return gtk::glib::Propagation::Proceed;
                        }
                        me.undo(redo);
                        gtk::glib::Propagation::Stop
                    })),
                ));
            }
            ws.root.add_controller(keys);
        }
        ws.setup_navigation();
        ws.setup_tabs(&tab_bar);
        ws.setup_shift_indicator(&run, &tab_bar);
        {
            let me = ws.clone();
            ws.tabs.connect_selected_page_notify(move |_| {
                if !me.restoring.get() {
                    if let Some(doc) = me.active_doc() {
                        me.show_doc(&doc);
                    }
                    me.schedule_session();
                }
            });
        }
        // Node Library (`reference/Node Library.png`): search + category tree over `/object_info`.
        side_stack_late.add_titled_with_icon(&library::page(&ws), Some("nodes"), "Nodes", "cg-node-graph-symbolic");
        // MTB browser (`reference/MTB.png`): input/ and output/ with subfolders and thumbnails.
        side_stack_late.add_titled_with_icon(&media::page(&ws), Some("media"), "MTB", "cg-folder-pictures-symbolic");
        // Resource Reaper (`reference/Memory and what to use.png`): ComfyUI_Cleaner's /reaper/* routes.
        side_stack_late.add_titled_with_icon(&reaper::page(&ws), Some("memory"), "Memory", "cg-power-profile-performance-symbolic");
        ws
    }

    /// Convert the open workflow to an API prompt and queue it.
    /// `front`: queue ahead of everything pending (frontend: shift+Run / Ctrl+Shift+Enter).
    /// Agents / scripts (`gapplication action … queue-file "'/path'"`, `comfy-gnome --queue PATH`):
    /// open a workflow JSON or a PNG with embedded workflow in a temporary tab and queue it once
    /// from this app, so the user sees the job, its live previews and its outputs here.
    /// Queue a workflow once without opening it (agent/script `--queue`).
    fn queue_headless(&self, name: &str, wf: &mut workflow::Workflow) {
        let Some(client) = self.client.borrow().clone() else {
            return self.append_log("[queue-file] not connected");
        };
        if self.registry.borrow().nodes.is_empty() {
            return self.append_log("[queue-file] node definitions not loaded yet");
        }
        for line in crate::dasiwa::before_queue(wf) {
            self.append_log(&line);
        }
        let (api_prompt, warnings) = prompt::build(wf, &self.registry.borrow());
        for w in warnings {
            self.append_log(&format!("[queue-file] {name}: {w}"));
        }
        let raw = wf.to_json();
        let (me, name, preview) = (self.clone(), name.to_owned(), self.preview_method.borrow().clone());
        glib::spawn_future_local(async move {
            let sent = raw.clone();
            let r = gio::spawn_blocking(move || client.queue_prompt(api_prompt, Some(sent), false, Some(&preview))).await;
            match r {
                Ok(Ok(id)) => {
                    me.job_wf.borrow_mut().insert(id.clone(), raw);
                    me.append_log(&format!("[queue-file] {name} queued: {id}"));
                }
                Ok(Err(e)) => me.append_log(&format!("[queue-file] {name} rejected: {e}")),
                Err(_) => me.append_log("[queue-file] worker panicked"),
            }
        });
    }

    pub fn queue_file(&self, path: &str) {
        let p = std::path::Path::new(path);
        let name = p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "queued".into());
        let parsed = std::fs::read(p).map_err(|e| e.to_string()).and_then(|b| {
            let text = if crate::pngmeta::is_png(&b) {
                crate::pngmeta::workflow(&b).ok_or_else(|| "PNG has no workflow metadata".to_owned())?
            } else {
                String::from_utf8_lossy(&b).into_owned()
            };
            let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
            workflow::Workflow::from_json(v)
        });
        match parsed {
            // No tab: opening one per job (WebKit page, DOM widgets) froze the app and the PC for
            // big batches. The job still lands in the queue sidebar; clicking it opens the graph.
            Ok(mut wf) => self.queue_headless(&name, &mut wf),
            Err(e) => self.append_log(&format!("[queue-file] {path}: {e}")),
        }
    }

    fn queue_prompt(&self, front: bool) {
        self.queue_prompt_to(front, None);
    }

    /// Queue, optionally pruned to `targets` (node ids of the open graph) and what feeds them
    /// (rgthree "Queue Selected Output Nodes").
    fn queue_prompt_to(&self, front: bool, targets: Option<&[String]>) {
        let Some(client) = self.client.borrow().clone() else {
            self.append_log("[run] not connected");
            return;
        };
        if !self.online.get() {
            self.append_log(&format!("[run] backend {} is offline — waiting for it to come back (start ComfyUI)", client.base_url()));
            return;
        }
        let Some(doc) = self.active_doc() else {
            self.append_log("[run] no workflow open");
            return;
        };
        if self.registry.borrow().nodes.is_empty() {
            self.append_log("[run] node definitions not loaded yet");
            return;
        }
        self.sync_doc(&doc);
        // Batch count: N copies, each with its own seed bump (web `app.queuePrompt(0, batchCount)`).
        let copies = self.count.value().clamp(1.0, 100.0) as u32;
        let reg = self.registry.borrow();
        let mut jobs = Vec::new();
        for i in 0..copies {
            let (api_prompt, warnings, raw) = {
                let mut d = doc.borrow_mut();
                for line in crate::dasiwa::before_queue(&mut d.wf) {
                    self.append_log(&line);
                }
                let (mut p, w) = prompt::build(&d.wf, &reg);
                if let Some(t) = targets {
                    prompt::prune(&mut p, t);
                }
                (p, w, d.wf.to_json())
            };
            let n = api_prompt.as_object().map_or(0, |o| o.len());
            if i == 0 {
                for w in warnings {
                    self.append_log(&format!("[run] {w}"));
                }
            }
            if n == 0 {
                self.append_log("[run] prompt is empty (all nodes muted, bypassed or unknown)");
                return;
            }
            if i == 0 {
                self.append_log(&format!("[run] queueing {n} nodes…"));
            }
            jobs.push((api_prompt, raw));
            graph_view::bump_controls(&mut doc.borrow_mut().wf, &reg);
        }
        drop(reg);
        if front {
            // "Queue front" prepends, so send our copies back to front to keep their order.
            jobs.reverse();
        }
        let me = self.clone();
        let preview = self.preview_method.borrow().clone();
        glib::spawn_future_local(async move {
            let queued = gio::spawn_blocking(move || {
                let mut out = Vec::new();
                for (api_prompt, raw) in jobs {
                    let id = client.queue_prompt(api_prompt, Some(raw.clone()), front, Some(&preview))?;
                    out.push((id, raw));
                }
                Ok::<Vec<(String, Value)>, String>(out)
            })
            .await;
            match queued {
                Ok(Ok(queued)) => {
                    // Keep the graph we sent: history only carries `extra_pnginfo` when the
                    // client put it there, and a foreign/old job may have none.
                    let ids: Vec<String> = queued.iter().map(|(id, _)| id.clone()).collect();
                    {
                        let mut cache = me.job_wf.borrow_mut();
                        if cache.len() > 200 {
                            cache.clear(); // ponytail: drop the lot, they are pruned by history anyway
                        }
                        cache.extend(queued);
                    }
                    doc.borrow().canvas.set_errors(vec![]);
                    me.append_log(&format!("[run] queued {} prompt(s): {}", ids.len(), ids.join(", ")));
                    me.stop_btn.set_sensitive(true);
                    me.interrupt_btn.set_sensitive(true);
                    *me.run_doc.borrow_mut() = Some(Rc::downgrade(&doc));
                    // Like the web frontend: step seeds (control_after_generate) once queued.
                    me.edited(&doc);
                }
                Ok(Err(e)) => {
                    doc.borrow().canvas.set_errors(api::node_errors(&e));
                    me.append_log(&format!("[run] rejected: {e}"))
                }
                Err(_) => me.append_log("[run] worker panicked"),
            }
        });
    }

    fn setup_navigation(&self) {
        let me = self.clone();
        self.queue_list.connect_map(move |_| me.refresh_queue());

        // row-selected, not row-activated: libadwaita rows don't fire activation reliably,
        // and this also gives keyboard navigation.
        let me = self.clone();
        self.wf_list.connect_row_selected(move |_, row| {
            let Some(row) = row else { return };
            // Row widget name = file path (index shifts when the list is filtered).
            let name = row.widget_name().to_string();
            if let Some(dir) = name.strip_prefix("dir:") {
                let opened = {
                    let mut o = me.wf_open.borrow_mut();
                    if !o.remove(dir) { o.insert(dir.to_owned()); true } else { false }
                };
                // Chevron is the first prefix added, i.e. the last child of the prefix box.
                if let Some(r) = row.downcast_ref::<adw::ActionRow>() {
                    set_chevron(r.upcast_ref(), opened);
                }
                let l = me.wf_list.clone();
                glib::idle_add_local_once(move || { l.unselect_all(); l.invalidate_filter(); });
                return;
            }
            let file = if name.is_empty() { me.files.borrow().get(row.index() as usize).cloned() } else { Some(name) };
            if let Some(f) = file {
                me.load_workflow(f);
            }
        });

        let me = self.clone();
        self.back.connect_clicked(move |_| {
            if let Some(doc) = me.active_doc() {
                doc.borrow_mut().path.pop();
                me.render_doc(&doc);
            }
        });

        // Tab switching updates the breadcrumb / back button.
        let me = self.clone();
        self.tabs.connect_selected_page_notify(move |_| {
            if let Some(doc) = me.active_doc() {
                me.show_trail(&doc);
                me.mirror(&doc);
            }
        });

        // Drop the doc when its tab is closed (button on the tab, Ctrl+W, …).
        let docs = self.docs.clone();
        let wf_list = self.wf_list.clone();
        self.tabs.connect_page_detached(move |_, page, _| {
            docs.borrow_mut().retain(|d| &d.borrow().page != page);
            // Clearing the selection is what lets a single click re-open the file:
            // row-selected only fires when the selection actually changes.
            wf_list.unselect_all();
        });

        let me = self.clone();
        self.wf_list.connect_map(move |_| me.refresh_workflows());
    }

    fn active_doc(&self) -> Option<DocRef> {
        let page = self.tabs.selected_page()?;
        self.docs.borrow().iter().find(|d| d.borrow().page == page).cloned()
    }

    fn active_canvas(&self) -> Option<canvas::Canvas> {
        self.active_doc().map(|d| d.borrow().canvas.clone())
    }

    /// Expand/collapse the Log & Preview dock (the strip toggle keeps working either way).
    pub(super) fn set_panel_collapsed(&self, collapsed: bool) {
        self.collapse.set_active(collapsed);
    }


    fn close_active(&self) {
        if let Some(page) = self.tabs.selected_page() {
            self.tabs.close_page(&page);
        }
    }

    /// Push the canvas wiring back into the workflow model before it is used
    /// (save, run, switching views).
    fn sync_doc(&self, doc: &DocRef) {
        if doc.borrow().blank {
            return; // nothing drawn yet: the model is the only truth
        }
        let (canvas, path) = {
            let d = doc.borrow();
            (d.canvas.clone(), d.path.clone())
        };
        let (nodes, links, groups) = canvas.scene();
        let (zoom, off) = canvas.view();
        let mut d = doc.borrow_mut();
        d.touched();
        match path.last() {
            None => {
                graph_view::sync(&mut d.wf.root, &nodes, &links, &groups);
                d.wf.root.reroutes = canvas.reroutes();
                // Persist the viewport like the web frontend (`extra.ds`): litegraph draws
                // `(pos + offset) * scale`, ours is `pos * zoom + off`.
                let ds = serde_json::json!({"scale": zoom, "offset": [off.0 / zoom, off.1 / zoom]});
                if let Some(extra) = d.wf.raw.get_mut("extra").and_then(|e| e.as_object_mut()) {
                    extra.insert("ds".into(), ds);
                }
            }
            Some(p) => {
                if let Some(sg) = d.wf.subgraphs.get_mut(p) {
                    graph_view::sync(&mut sg.graph, &nodes, &links, &groups);
                    sg.graph.reroutes = canvas.reroutes();
                    // The boundaries move like nodes; their rect is the saved `bounding`.
                    for n in &nodes {
                        let r = Some([n.pos.0, n.pos.1, n.size.0, n.size.1]);
                        match n.io {
                            Some(false) => sg.input_node = r,
                            Some(true) => sg.output_node = r,
                            None => {}
                        }
                    }
                }
                // A wire dropped on a boundary's trailing socket becomes a new input/output;
                // one cut again takes it (and the host node's socket) with it.
                graph_view::grow_inputs(&mut d.wf, p);
                graph_view::grow_outputs(&mut d.wf, p);
                if let Some(sg) = d.wf.subgraphs.get_mut(p) {
                    graph_view::sync_io(sg);
                }
                graph_view::prune_inputs(&mut d.wf, p);
                graph_view::prune_outputs(&mut d.wf, p);
            }
        }
        graph_view::fit_instance_outputs(&mut d.wf);
    }

    fn set_dirty(&self, doc: &DocRef, dirty: bool) {
        if dirty {
            self.checkpoint(doc);
            self.schedule_session(); // every edit path lands here, widget edits included
        }
        let mut d = doc.borrow_mut();
        if d.dirty == dirty {
            return;
        }
        d.dirty = dirty;
        tabmenu::retitle(&d);
    }

    /// Record an undo step if the workflow changed since the last snapshot.
    /// Every edit path ends in `set_dirty(doc, true)`, so this is the single hook.
    fn checkpoint(&self, doc: &DocRef) {
        self.sync_doc(doc);
        let mut d = doc.borrow_mut();
        let now = snapshot(&d.wf);
        if same_json(&now, &d.snap) {
            return; // also 300 vs 300.0: rendering re-stores sizes as floats, not an edit
        }
        if std::env::var_os("CG_UNDO_DEBUG").is_some() {
            eprintln!("[undo] step: {}", undo_diff(&d.snap, &now));
        }
        let prev = std::mem::replace(&mut d.snap, now);
        drop(d);
        self.last_edit.take();
        self.mirror(doc);
        let mut d = doc.borrow_mut();
        d.undo.push(prev);
        if d.undo.len() > UNDO_MAX {
            d.undo.remove(0);
        }
        d.redo.clear();
    }

    /// Ctrl+Z (`redo == false`) / Ctrl+Shift+Z, Ctrl+Y.
    fn undo(&self, redo: bool) {
        let Some(doc) = self.active_doc() else { return };
        self.checkpoint(&doc); // pending canvas changes become a step first
        {
            let mut d = doc.borrow_mut();
            let Some(mut target) = (if redo { d.redo.pop() } else { d.undo.pop() }) else {
                drop(d);
                self.append_log(if redo { "[edit] nothing to redo" } else { "[edit] nothing to undo" });
                return;
            };
            // Keep the current viewport.
            if let Some(ds) = d.wf.raw.get("extra").and_then(|e| e.get("ds")).cloned() {
                if let Some(e) = target.get_mut("extra").and_then(Value::as_object_mut) {
                    e.insert("ds".into(), ds);
                }
            }
            let Ok(wf) = workflow::Workflow::from_json(target) else { return };
            let cur = std::mem::replace(&mut d.snap, snapshot(&wf));
            if redo { d.undo.push(cur) } else { d.redo.push(cur) }
            d.wf = wf;
            // Drop subgraph levels that no longer exist.
            let keep = d.path.iter().take_while(|p| d.wf.subgraphs.contains_key(*p)).count();
            d.path.truncate(keep);
            d.dirty = true;
            tabmenu::retitle(&d);
        }
        crate::implant::forget(); // a whole other graph: reload rather than replay
        self.refresh_doc(&doc);
        self.rebase(&doc);
    }

    /// Take the canvas' view of the model as the baseline without recording a step.
    /// Rendering normalises a few things (node sizes, outputs fitted to subgraphs …);
    /// counting those as an edit made the next checkpoint after an undo a phantom step
    /// that also cleared the redo stack.
    fn rebase(&self, doc: &DocRef) {
        self.sync_doc(doc);
        let mut d = doc.borrow_mut();
        d.snap = snapshot(&d.wf);
        self.settle.set(Some(std::time::Instant::now()));
    }

    fn settling(&self) -> bool {
        self.settle.get().is_some_and(|t| t.elapsed() < Duration::from_millis(1500))
    }

    fn save_active(&self) {
        match self.active_doc() {
            Some(doc) => self.save_doc(&doc, None),
            None => self.append_log("[save] no workflow open"),
        }
    }

    /// `GET /queue` → update the sidebar list (called on every WS status event).
    fn refresh_queue(&self) {
        let Some(client) = self.client.borrow().clone() else { return };
        if !self.online.get() || self.queue_due.replace(true) { return }
        let me = self.clone();
        // Debounced: a batch fires several WS events per job; each used to rebuild the list.
        glib::timeout_add_local_once(Duration::from_millis(150), move || { glib::spawn_future_local(async move {
            me.queue_due.set(false);
            match gio::spawn_blocking(move || client.queue()).await {
                Ok(Ok(q)) => me.set_queue(q),
                Ok(Err(e)) => me.append_log(&format!("[queue] {e}")),
                Err(_) => me.append_log("[queue] worker panicked"),
            }
        }); });
    }

    /// Batch-mode button: apply, save to the backend's settings, refresh the button label.
    fn set_batch(&self, mode: &str, n: f64) {
        for (k, v) in [(settings::BATCH_STEP, Value::from(mode)), (settings::BATCH_N, Value::from(n))] {
            settings::apply_gnome(k, &v);
            if let Some(c) = self.client.borrow().clone() {
                glib::spawn_future_local(async move {
                    let _ = gio::spawn_blocking(move || c.set_setting(k, v)).await;
                });
            }
        }
        (self.queue_ui)();
    }

    pub(crate) fn apply_queue_ui(&self) {
        (self.queue_ui)();
        self.queue_key.borrow_mut().clear();
        self.refresh_queue();
    }

    /// Bring the queue sidebar up to date. Only what changed is rebuilt: a batch fires this on
    /// every job, and a hundred finished runs are a hundred rows with thumbnails and menus.
    fn set_queue(&self, q: api::Queue) {
        let now: Vec<String> = q.running.iter().chain(&q.pending).map(|i| i.prompt_id.clone()).collect();
        let gone: Vec<String> = self.live_ids.replace(now.clone()).into_iter().filter(|id| !now.contains(id)).collect();
        for id in gone.into_iter().filter(|id| !self.history.borrow().iter().any(|r| &r.prompt_id == id)) {
            self.note_finished(Some(id));
        }
        let done_only = self.queue_done.get();
        let hist = self.history.borrow();
        let mut rows = self.queue_rows.borrow_mut();
        let hist = &hist[if rows.all { 0 } else { hist.len().saturating_sub(RUNS_SHOWN) }..];
        let ids: Vec<String> = hist.iter().map(|h| h.prompt_id.clone()).collect();
        let key = format!("{q:?}|{done_only}");
        // An emptied key asks for a full rebuild (settings, reconnect).
        let fresh = self.queue_key.borrow().is_empty();
        if !fresh && *self.queue_key.borrow() == key && rows.ids == ids {
            return;
        }
        *self.queue_key.borrow_mut() = key;
        self.q_clear.set_sensitive(!q.pending.is_empty());
        // Running job counts too: "1" while one renders, not "0".
        self.q_count.set_label(&(q.running.len() + q.pending.len()).to_string());
        let busy = !q.running.is_empty();
        self.stop_btn.set_sensitive(busy);
        self.interrupt_btn.set_sensitive(busy);
        let client = self.client.borrow().clone();
        let list = &self.queue_list;

        // Finished runs: new ones go on top, ones past the cap leave at the bottom.
        let update = if fresh || rows.ids.is_empty() { None } else { run_update(&rows.ids, &ids) };
        let selected: Vec<String> = list.selected_rows().iter().map(|r| r.widget_name().to_string()).collect();
        let keep = if update.is_some() { rows.live } else { i32::MAX };
        // The live rows (or everything) are replaced.
        for _ in 0..keep {
            let Some(row) = list.row_at_index(0) else { break };
            list.remove(&row);
        }
        let mut live = 0;
        let mut add_live = |w: &gtk::Widget| {
            list.insert(w, live);
            live += 1;
        };
        if !done_only {
            // `once` here used to cap the list at one running + one pending row, which is why
            // only two queued jobs ever showed up.
            let mut jobs: Vec<_> = q.running.iter().map(|i| (true, i)).chain(q.pending.iter().map(|i| (false, i))).collect();
            if settings::queue_cfg()[1] == "newest" {
                jobs.reverse();
            }
            // Rendering every pending row froze the UI on big batches; the rest is a summary row.
            const LIVE_MAX: usize = 50;
            let hidden = jobs.len().saturating_sub(LIVE_MAX);
            jobs.truncate(LIVE_MAX);
            for (running, item) in jobs {
                add_live(self.live_row(running, item, client.clone()).upcast_ref());
            }
            if hidden > 0 {
                let row = adw::ActionRow::builder().title(format!("+{hidden} more pending")).css_classes(["dim-label"]).activatable(false).selectable(false).build();
                add_live(row.upcast_ref());
            }
        }
        if live_is_empty(done_only, &q) && hist.is_empty() {
            let msg = if done_only { "No finished runs yet" } else { "Queue is empty" };
            add_live(adw::ActionRow::builder().title(msg).css_classes(["dim-label"]).build().upcast_ref());
        }

        // Finished runs, newest first, grouped by day like the web UI's history list.
        let fresh_runs = match update {
            Some((added, dropped)) => {
                for _ in 0..dropped {
                    let last = || (0..).map_while(|i| list.row_at_index(i)).last();
                    if let Some(r) = last() {
                        list.remove(&r);
                    }
                    // Its day's heading has nothing under it any more.
                    if let Some(r) = last().filter(|r| r.index() >= live && r.widget_name() == DAY_ROW) {
                        list.remove(&r);
                    }
                }
                added
            }
            None => {
                rows.day.clear();
                hist.len()
            }
        };
        // Oldest first, each put on top of the ones before it.
        for run in &hist[hist.len() - fresh_runs..] {
            let day = run.finished.map(day_label).unwrap_or_default();
            let head = !day.is_empty() && day != rows.day;
            if head {
                rows.day = day.clone();
                list.insert(&day_row(&day), live);
            }
            let row = self.run_row(run, client.clone());
            // Below the heading of its day, when there is one.
            let at = live + i32::from(list.row_at_index(live).is_some_and(|r| r.widget_name() == DAY_ROW));
            list.insert(&row, at);
            if selected.contains(&run.prompt_id) {
                list.select_row(Some(&row));
            }
        }
        rows.live = live;
        rows.ids = ids;
    }

    /// Scrolled close to the end of the queue list: append the older runs.
    fn more_runs(&self) {
        let mut rows = self.queue_rows.borrow_mut();
        let hist = self.history.borrow();
        let older = hist.len().saturating_sub(rows.ids.len());
        // Only if the list is exactly the newest runs (an update may be on its way).
        if rows.all || older == 0 || !hist[older..].iter().map(|h| &h.prompt_id).eq(rows.ids.iter()) {
            return;
        }
        rows.all = true;
        let client = self.client.borrow().clone();
        let mut day = hist[older].finished.map(day_label).unwrap_or_default();
        for run in hist[..older].iter().rev() {
            let d = run.finished.map(day_label).unwrap_or_default();
            if !d.is_empty() && d != day {
                self.queue_list.append(&day_row(&d));
                day = d;
            }
            self.queue_list.append(&self.run_row(run, client.clone()));
        }
        rows.ids = hist.iter().map(|h| h.prompt_id.clone()).collect();
    }

    /// Open run `id` in the lightbox; Up / Down there walk every finished run with pictures.
    fn show_run(&self, id: &str) {
        let jobs: Vec<Job> = self.history.borrow().iter().rev().filter(|r| !r.images.is_empty())
            .map(|r| (r.images.iter().map(|i| (i.filename.clone(), i.query())).collect(), r.cover().unwrap_or(0), r.prompt_id.clone()))
            .collect();
        if let Some(at) = jobs.iter().position(|j| j.2 == id) {
            self.show_lightbox_jobs(Rc::new(jobs), at);
        }
    }

    /// Queue row of a running or pending job.
    fn live_row(&self, running: bool, item: &api::QueueItem, client: Option<api::Client>) -> adw::ActionRow {
        let row = adw::ActionRow::builder()
            .title(format!("{} #{}", if running { "Running" } else { "Pending" }, item.number))
            .subtitle(format!(
                "{} · {} nodes · {}",
                &item.prompt_id[..item.prompt_id.len().min(8)],
                item.nodes,
                item.classes
            ))
            .activatable(true)
            .tooltip_text("Open workflow in a new tab")
            .build();
        let (me, id) = (self.clone(), item.prompt_id.clone());
        row.connect_activated(move |_| me.open_job_workflow(&id));
        let btn = gtk::Button::builder()
            .icon_name(if running { "cg-media-playback-stop-symbolic" } else { "cg-edit-delete-symbolic" })
            .tooltip_text(if running { "Interrupt" } else { "Remove from queue" })
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        let (me, id, running, c) = (self.clone(), item.prompt_id.clone(), running, client.clone());
        btn.connect_clicked(move |_| {
            let Some(c) = c.clone() else { return };
            let (id, me) = (id.clone(), me.clone());
            me.append_log(if running { "[queue] interrupt" } else { "[queue] remove" });
            glib::spawn_future_local(async move {
                let res = gio::spawn_blocking(move || {
                    if running { c.interrupt() } else { c.delete_queued(&[id]) }
                })
                .await;
                match res {
                    Ok(Ok(())) => {}
                    Ok(Err(e)) => me.append_log(&format!("[queue] {e}")),
                    Err(_) => {}
                }
            });
        });
        row.add_suffix(&btn);
        let (me2, id2) = (self.clone(), item.prompt_id.clone());
        let more = gtk::Button::builder()
            .icon_name("cg-view-more-symbolic")
            .tooltip_text("Job actions")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        more.connect_clicked(move |b| {
            let f = {
                let (me3, id3) = (me2.clone(), id2.clone());
                move || me3.open_job_workflow(&id3)
            };
            let entries = vec![
                item_i("cg-document-open-symbolic", "Open Workflow in New Tab", true, f),
                Entry::Line,
                if running {
                    danger("Interrupt", { let me3 = me2.clone(); move || me3.interrupt() })
                } else {
                    let (me3, id3) = (me2.clone(), id2.clone());
                    danger("Remove from queue", move || me3.drop_queued(&id3))
                },
            ];
            let (w, h) = (b.width() as f64, b.height() as f64);
            me2.show_menu(b, w, h, entries);
        });
        row.add_suffix(&more);
        row
    }

    /// Queue row of a finished run.
    fn run_row(&self, run: &api::HistoryEntry, client: Option<api::Client>) -> adw::ActionRow {
        // Runs without image outputs still list: their workflow can be reopened.
        let cover = run.cover().unwrap_or(0);
        let first = run.images.get(cover);
        let dur = match run.duration() {
            Some(s) => format!("{s:.2}s"),
            None => "finished".to_string(),
        };
        let mut count = match run.images.len() {
            0 | 1 => dur,
            n => format!("{dur} · {n} images"),
        };
        if let Some(t) = run.finished.and_then(|ms| glib::DateTime::from_unix_local(ms / 1000).ok()).and_then(|d| d.format("%-d %b %Y · %H:%M:%S").ok()) {
            count = format!("{count}\n<small>{t}</small>");
        }
        let row = adw::ActionRow::builder()
            .title(first.map_or_else(|| format!("Job {}", &run.prompt_id[..run.prompt_id.len().min(8)]), |f| f.filename.clone()))
            .subtitle(count)
            .title_lines(1)
            .subtitle_lines(2)
            .activatable(true)
            .tooltip_text(if first.is_some() { "Open at full size" } else { "Open workflow in a new tab" })
            .build();
        let thumb = gtk::Image::from_paintable(None::<&gtk::gdk::Texture>);
        let q = first.map(api::OutputImage::query).unwrap_or_default();
        thumb.set_pixel_size(44);
        thumb.set_css_classes(&["card", "queue-thumb"]);
        let av = first.map(|f| api::media_kind(&f.filename)).filter(|k| matches!(k, api::Kind::Video | api::Kind::Audio));
        if let Some(k) = av {
            thumb.set_icon_name(Some(if k == api::Kind::Video { "video-x-generic-symbolic" } else { "audio-x-generic-symbolic" }));
            thumb.set_pixel_size(24);
            thumb.set_size_request(44, 44);
        } else if first.is_none() {
            thumb.set_icon_name(Some("cg-document-open-symbolic"));
            thumb.set_pixel_size(20);
            thumb.set_size_request(44, 44);
        }
        match self.thumbs.borrow().get(&q) {
            Some(t) => {
                thumb.set_pixel_size(44);
                thumb.set_paintable(Some(t));
            }
            None if q.is_empty() => {}
            // Already being fetched for an earlier rebuild of the list.
            None if !self.thumb_busy.borrow_mut().insert(q.clone()) => {
                let (me, pic, key) = (self.clone(), thumb.clone(), q.clone());
                glib::timeout_add_local(Duration::from_millis(500), move || {
                    if let Some(t) = me.thumbs.borrow().get(&key) {
                        pic.set_pixel_size(44);
                        pic.set_paintable(Some(t));
                        return glib::ControlFlow::Break;
                    }
                    if me.thumb_busy.borrow().contains(&key) && pic.root().is_some() { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
                });
            }
            None => {
                if let Some(client) = client.clone() {
                    let (me, pic, key) = (self.clone(), thumb.clone(), q.clone());
                    let video = av == Some(api::Kind::Video);
                    glib::spawn_future_local(async move {
                        // Videos: the first frame, like the canvas's Load Video preview.
                        let res = gio::spawn_blocking(move || {
                            let b = if video { video_frame_view(&client, &key)? } else { view_retry(&client, &key)? };
                            thumb_texture(&b, 88).ok_or_else(|| "undecodable".to_owned())
                        })
                        .await;
                        me.thumb_busy.borrow_mut().remove(&q);
                        if let Ok(Ok(t)) = res {
                            {
                                me.thumbs.borrow_mut().insert(q, t.clone());
                                pic.set_pixel_size(44); // a video's icon was smaller
                                pic.set_paintable(Some(&t));
                            }
                        }
                    });
                }
            }
        }
        row.add_prefix(&thumb);
        let items: Vec<(String, String)> =
            run.images.iter().map(|i| (i.filename.clone(), i.query())).collect();
        let (me, act, pid) = (self.clone(), items.clone(), run.prompt_id.clone());
        let open: Rc<dyn Fn()> = Rc::new(move || if act.is_empty() { me.open_job_workflow(&pid) } else { me.show_run(&pid) });
        row.set_widget_name(&run.prompt_id);
        // Enter / double click activate; a plain single click opens too, but Ctrl / Shift
        // clicks only (multi-)select — GtkListBox does that part itself.
        let o = open.clone();
        row.connect_activated(move |_| o());
        let single = gtk::GestureClick::new();
        // Shift+click: select every row from the anchor to here (Ctrl+Shift adds the range).
        // Done here because GtkListBox loses its own anchor whenever the list is rebuilt.
        {
            let (me, row2, pid) = (self.clone(), row.clone(), run.prompt_id.clone());
            single.connect_pressed(move |g, _, x, y| {
                let m = g.current_event_state();
                if g.widget().is_some_and(|w| on_button(&w, x, y)) {
                    return;
                }
                if !m.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
                    *me.q_anchor.borrow_mut() = pid.clone();
                    return;
                }
                g.set_state(gtk::EventSequenceState::Claimed);
                let list = &me.queue_list;
                let anchor = me.q_anchor.borrow().clone();
                let (mut a, b) = (None, row2.index());
                let mut i = 0;
                while let Some(r) = list.row_at_index(i) {
                    if r.widget_name() == anchor.as_str() {
                        a = Some(i);
                    }
                    i += 1;
                }
                if !m.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
                    list.unselect_all();
                }
                let a = a.unwrap_or(b);
                for i in a.min(b)..=a.max(b) {
                    if let Some(r) = list.row_at_index(i).filter(|r| r.is_selectable()) {
                        list.select_row(Some(&r));
                    }
                }
            });
        }
        single.connect_released(move |g, n, x, y| {
            let m = g.current_event_state();
            if n == 1 && !g.widget().is_some_and(|w| on_button(&w, x, y)) && !m.intersects(gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::SHIFT_MASK) {
                open();
            }
        });
        row.add_controller(single);
        let imgs_all = run.images.clone();
        let (me2, id2, imgs, pic) = (self.clone(), run.prompt_id.clone(), items.clone(), first.cloned());
        let more = gtk::Button::builder()
            .icon_name("cg-view-more-symbolic")
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        more.connect_clicked(move |b| {
            let mut entries = vec![item_i("cg-document-open-symbolic", "Open Workflow in New Tab", true, {
                let (me3, id3) = (me2.clone(), id2.clone());
                move || me3.open_job_workflow(&id3)
            })];
            if !imgs.is_empty() {
                let (me3, id3) = (me2.clone(), id2.clone());
                entries.push(item_i("cg-zoom-in-symbolic", "Open Image at Full Size", true, move || {
                    me3.show_run(&id3)
                }));
            }
            if let Some(img) = pic.clone() {
                let (me3, q3) = (me2.clone(), img.query());
                if matches!(api::media_kind(&img.filename), api::Kind::Image | api::Kind::Anim) {
                    entries.push(item_i("cg-edit-copy-symbolic", "Copy Image", true, move || me3.copy_image(&q3)));
                }
                let (me3, i3) = (me2.clone(), img.clone());
                entries.push(item_i("cg-view-grid-symbolic", "Open in New Workflow", true, move || {
                    me3.open_image_in_new_workflow(&i3)
                }));
                let (me4, i4) = (me2.clone(), img);
                entries.push(item_i("cg-folder-symbolic", "Open Item Location", true, move || me4.open_item_location(&i4)));
            }
            entries.push(menus::Entry::Line);
            entries.push(me2.delete_runs_entry(vec![(id2.clone(), imgs_all.clone())]));
            let (w, h) = (b.width() as f64, b.height() as f64);
            me2.show_menu(b, w, h, entries);
        });
        row.add_suffix(&more);
        // Drag the picture onto a canvas to open its workflow (or load it as a node).
        if let Some(img) = first.cloned() {
            let (n, q) = (img.filename.clone(), img.query());
            let thumb2 = thumb.clone();
            row.add_controller(self.picture_source(move |_, _| {
                // The picture itself, not the row's widget: the list is rebuilt while jobs run,
                // and an icon painted from a destroyed widget is one crash suspect.
                Some((pictures::Dragged { name: n.clone(), query: Some(q.clone()), ..Default::default() }, thumb2.paintable()))
            }));
        }
        // Right click anywhere on the row: the picture actions, where the pointer is. On a
        // selected row they apply to every selected run (Ctrl / Shift + click to select).
        {
            let (me3, row2) = (self.clone(), row.clone());
            let click = gtk::GestureClick::new();
            click.set_button(3);
            click.connect_pressed(move |g, _, x, y| {
                g.set_state(gtk::EventSequenceState::Claimed);
                let list = me3.queue_list.clone();
                if !row2.is_selected() {
                    list.unselect_all();
                    list.select_row(Some(&row2));
                }
                let ids: Vec<String> = list.selected_rows().iter().map(|r| r.widget_name().to_string()).collect();
                let runs: Vec<api::HistoryEntry> = me3.history.borrow().iter().filter(|h| ids.contains(&h.prompt_id)).cloned().collect();
                let pics: Vec<api::OutputImage> = runs.iter().filter_map(|r| r.cover().map(|i| r.images[i].clone())).collect();
                let mut entries = Vec::new();
                if !pics.is_empty() {
                    if let [one] = &pics[..] {
                        let (m, q) = (me3.clone(), one.query());
                        if matches!(api::media_kind(&one.filename), api::Kind::Image | api::Kind::Anim) {
                            entries.push(item_i("cg-edit-copy-symbolic", "Copy Image", true, move || m.copy_image(&q)));
                        }
                    }
                    let (a, b) = (me3.clone(), pics.clone());
                    let mut dirs: Vec<api::OutputImage> = Vec::new();
                    for p in &pics {
                        if !dirs.iter().any(|d| d.subfolder == p.subfolder && d.kind == p.kind) {
                            dirs.push(p.clone());
                        }
                    }
                    let (c2, d2) = (me3.clone(), dirs);
                    entries.push(item_i("cg-view-grid-symbolic", if b.len() > 1 { "Open in New Workflows" } else { "Open in New Workflow" }, true, move || {
                        b.iter().for_each(|i| a.open_image_in_new_workflow(i))
                    }));
                    entries.push(item_i("cg-folder-symbolic", "Open Item Location", true, move || d2.iter().for_each(|i| c2.open_item_location(i))));
                    entries.push(menus::Entry::Line);
                }
                entries.push(me3.delete_runs_entry(runs.into_iter().map(|r| (r.prompt_id, r.images)).collect()));
                me3.show_menu(&row2, x, y, entries);
            });
            row.add_controller(click);
        }
        row
    }

    /// Open the graph a queued (running or pending) or finished prompt was made from,
    /// in a new temporary tab — the web UI's "Open Workflow in New Tab".
    fn open_job_workflow(&self, prompt_id: &str) {
        let label = prompt_id[..prompt_id.len().min(8)].to_string();
        // Our own jobs first: the graph we queued is exactly what was run.
        let cached = self.job_wf.borrow().get(prompt_id).cloned();
        if let Some(v) = cached {
            match workflow::Workflow::from_json(v) {
                Ok(wf) => {
                    self.open_temp(&format!("Job {label}"), wf);
                    self.append_log(&format!("[queue] opened the workflow of job {label}"));
                }
                Err(e) => self.append_log(&format!("[queue] job {label}: {e}")),
            }
            return;
        }
        let Some(client) = self.client.borrow().clone() else { return };
        let (me, id) = (self.clone(), prompt_id.to_string());
        glib::spawn_future_local(async move {
            let res = gio::spawn_blocking(move || client.job_workflow(&id)).await;
            match res {
                Ok(Ok(Some(v))) => match workflow::Workflow::from_json(v) {
                    Ok(wf) => {
                        me.open_temp(&format!("Job {label}"), wf);
                        me.append_log(&format!("[queue] opened the workflow of job {label}"));
                    }
                    Err(e) => me.append_log(&format!("[queue] job {label}: {e}")),
                },
                Ok(Ok(None)) => me.append_log(&format!("[queue] job {label} carries no embedded workflow (queued by another client)")),
                Ok(Err(e)) => me.append_log(&format!("[queue] {e}")),
                Err(_) => {}
            }
        });
    }

    /// "Delete from Disk": the finished runs' files are removed for good (after one confirmation)
    /// and the runs leave the queue list. Comfy-GNOME only — the web UI has no such item.
    fn delete_runs_entry(&self, runs: Vec<(String, Vec<api::OutputImage>)>) -> menus::Entry {
        let me = self.clone();
        let files: Vec<String> = runs.iter().flat_map(|(_, i)| i.iter().map(|i| i.filename.clone())).collect();
        let label = if runs.len() > 1 { format!("Delete {} Runs from Disk…", runs.len()) } else if files.len() > 1 { "Delete Files from Disk…".into() } else { "Delete File from Disk…".into() };
        menus::danger(&label, move || {
            let (me, runs) = (me.clone(), runs.clone());
            let body = if files.is_empty() {
                "These runs have no files; they are only removed from the list.".to_owned()
            } else if files.len() > 6 {
                format!("{} files ({}, …) cannot be recovered.", files.len(), files[..3].join(", "))
            } else {
                format!("{} cannot be recovered.", files.join(", "))
            };
            let dlg = adw::AlertDialog::builder().heading("Delete permanently?").body(body).close_response("cancel").build();
            dlg.add_response("cancel", "Cancel");
            dlg.add_response("delete", "Delete");
            dlg.set_response_appearance("delete", adw::ResponseAppearance::Destructive);
            let win = me.root.root().and_downcast::<gtk::Window>();
            dlg.choose(win.as_ref(), gio::Cancellable::NONE, move |r| {
                if r.as_str() == "delete" {
                    for (id, imgs) in &runs {
                        me.delete_run(id, imgs);
                    }
                }
            });
        })
    }

    fn delete_run(&self, prompt_id: &str, images: &[api::OutputImage]) {
        let root = self.root_dir.borrow().clone();
        if root.is_none() && !images.is_empty() {
            return self.append_log("[queue] no ComfyUI folder known — set it in Settings");
        }
        for img in images {
            // Only the output/temp folders, and never a path that climbs out of them.
            let kind = if img.kind.is_empty() { "output" } else { img.kind.as_str() };
            let rel = std::path::Path::new(&img.subfolder).join(&img.filename);
            let safe = matches!(kind, "output" | "temp") && rel.components().all(|c| matches!(c, std::path::Component::Normal(_)));
            let path = root.as_ref().unwrap().join(kind).join(&rel);
            match safe.then(|| std::fs::remove_file(&path)) {
                Some(Ok(())) => self.append_log(&format!("[queue] deleted {}", path.display())),
                Some(Err(e)) if e.kind() == std::io::ErrorKind::NotFound => {}
                Some(Err(e)) => return self.append_log(&format!("[queue] could not delete {}: {e}", path.display())),
                None => return self.append_log(&format!("[queue] refused to delete {}", img.filename)),
            }
        }
        self.history.borrow_mut().retain(|h| h.prompt_id != prompt_id);
        self.refresh_queue();
        if let Some(client) = self.client.borrow().clone() {
            let (me, id) = (self.clone(), prompt_id.to_owned());
            glib::spawn_future_local(async move {
                if let Ok(Err(e)) = gio::spawn_blocking(move || client.delete_history(&[id])).await {
                    me.append_log(&format!("[history] {e}"));
                }
            });
        }
    }

    /// Drop one pending prompt from the queue.
    fn drop_queued(&self, id: &str) {
        let Some(client) = self.client.borrow().clone() else { return };
        let (me, id) = (self.clone(), id.to_string());
        me.append_log("[queue] remove");
        glib::spawn_future_local(async move {
            match gio::spawn_blocking(move || client.delete_queued(&[id])).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => me.append_log(&format!("[queue] {e}")),
                Err(_) => {}
            }
        });
    }

    /// Pull the last finished runs from `/history` (they survive an app restart).
    fn load_history(&self) {
        let Some(client) = self.client.borrow().clone() else { return };
        let me = self.clone();
        glib::spawn_future_local(async move {
            match gio::spawn_blocking(move || client.history(100)).await {
                Ok(Ok(list)) => {
                    *me.history.borrow_mut() = list;
                    me.refresh_queue();
                }
                Ok(Err(e)) => me.append_log(&format!("[history] {e}")),
                Err(_) => {}
            }
        });
    }

    /// A prompt just finished: record it in the completed list. The server may write the
    /// history entry a moment after the websocket event, so a miss re-reads the whole list.
    fn note_finished(&self, prompt_id: Option<String>) {
        let Some(client) = self.client.borrow().clone() else { return };
        let id = prompt_id.unwrap_or_default();
        let me = self.clone();
        glib::spawn_future_local(async move {
            if id.is_empty() {
                me.load_history();
                return;
            }
            match gio::spawn_blocking(move || client.history_entry(&id)).await {
                Ok(Ok(Some(e))) => {
                    {
                        let mut h = me.history.borrow_mut();
                        if !h.iter().any(|x| x.prompt_id == e.prompt_id) {
                            h.push(e);
                        }
                        // Same cap as load_history; oldest first in the vec.
                        let extra = h.len().saturating_sub(100);
                        h.drain(..extra);
                    }
                    me.refresh_queue();
                }
                Ok(Ok(None)) => {
                    let me2 = me.clone();
                    glib::timeout_add_local_once(Duration::from_millis(500), move || me2.load_history());
                }
                Ok(Err(e)) => me.append_log(&format!("[history] {e}")),
                Err(_) => {}
            }
        });
    }

    /// DaSiWa system monitor snapshot → header readout (no-op when that pack is absent).
    fn update_monitor(&self, data: &serde_json::Value) {
        let Some(cpu) = data["cpu_percent"].as_f64() else { return };
        let ram = &data["ram"];
        let gb = |b: f64| b / 1024.0 / 1024.0 / 1024.0;
        self.monitor.set_text(&match ram["percent"].as_f64() {
            Some(p) => format!("CPU {cpu:.0}% · RAM {p:.0}%"),
            None => format!("CPU {cpu:.0}%"),
        });
        let mut detail = format!(
            "CPU {cpu:.1}% of {} threads\nRAM {:.1}/{:.1} GB",
            data["cpu_count"].as_u64().unwrap_or(0),
            gb(ram["used"].as_f64().unwrap_or(0.0)),
            gb(ram["total"].as_f64().unwrap_or(0.0))
        );
        if let Some(swap) = data["swap"]["percent"].as_f64() {
            detail += &format!(" · swap {swap:.0}%");
        }
        let mem = (ram["percent"].as_f64().unwrap_or(0.0), data["swap"]["used"].as_f64().unwrap_or(0.0));
        self.mem.set(mem);
        if let Some(w) = self.run_watch.borrow_mut().as_mut() {
            w.peak_ram = w.peak_ram.max(mem.0);
            w.peak_swap = w.peak_swap.max(mem.1);
        }
        for (i, g) in data["gpus"].as_array().into_iter().flatten().enumerate() {
            detail += &format!(
                "\nGPU{i} {}: {:.0}% · {:.1}/{:.1} GB",
                g["name"].as_str().unwrap_or("?"),
                g["utilization"].as_f64().unwrap_or(0.0),
                gb(g["memory_used"].as_f64().unwrap_or(0.0)),
                gb(g["memory_total"].as_f64().unwrap_or(0.0))
            );
            if let Some(t) = g["temperature"].as_f64() {
                detail += &format!(" · {t:.0}°C");
            }
        }
        self.monitor_detail.set_text(&detail);
        self.monitor_btn.set_visible(true);
    }

    /// Decode image bytes (PNG/JPEG) and put them in the Preview tab.
    fn show_texture(&self, tex: &gtk::gdk::Texture, caption: &str) {
        self.preview.set_paintable(Some(tex));
        self.preview_caption.set_text(caption);
        self.preview_caption.set_visible(true);
        self.preview.set_visible(true);
        self.preview_empty.set_visible(false);
        self.bottom.set_visible_child_name("preview");
    }

    /// D2 Progress Preview on `execution_success`: the run's first output image, clickable.
    fn d2_success(&self, prompt_id: &str) {
        if !self.d2.active() || !self.d2.new_prompt(prompt_id) {
            return;
        }
        let Some(client) = self.client.borrow().clone() else { return };
        let (me, id) = (self.clone(), prompt_id.to_owned());
        glib::spawn_future_local(async move {
            let got = gio::spawn_blocking(move || {
                let e = client.history_entry(&id)?.ok_or("not in history")?;
                let items: Vec<(String, String)> = e
                    .images
                    .iter()
                    .filter(|i| api::media_kind(&i.filename) == api::Kind::Image)
                    .map(|i| (i.filename.clone(), i.query()))
                    .collect();
                let first = items.first().map(|i| client.view_query(&i.1)).transpose()?;
                let tex = first.map(|b| gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(b)).ok());
                Ok::<_, String>((items, tex))
            })
            .await;
            match got {
                Ok(Ok((items, Some(tex)))) => {
                    me.d2.show(tex.as_ref(), true);
                    *me.d2.items.borrow_mut() = if tex.is_some() { items } else { Vec::new() };
                }
                Ok(Ok((_, None))) => me.d2.show(None, false),
                Ok(Err(e)) => {
                    me.append_log(&format!("[d2 preview] {e}"));
                    me.d2.show(None, false);
                }
                Err(_) => {}
            }
        });
    }

    /// Paint a live sampler frame on the node the backend says is displaying it.
    /// `display_node_id` already resolves ephemeral/subgraph workers to their host.
    /// Decode a sampler frame in a worker, then show it. One at a time: frames that arrive
    /// meanwhile replace each other, so a fast sampler cannot pile up work.
    fn live_frame(&self, node: Option<String>, bytes: Vec<u8>) {
        thread_local!(static NEXT: RefCell<(bool, Option<(Option<String>, Vec<u8>)>)> = const { RefCell::new((false, None)) });
        let busy = NEXT.with_borrow_mut(|n| {
            n.1 = Some((node, bytes));
            std::mem::replace(&mut n.0, true)
        });
        if busy {
            return;
        }
        let me = self.clone();
        glib::spawn_future_local(async move {
            while let Some((node, bytes)) = NEXT.with_borrow_mut(|n| n.1.take()) {
                let got = gio::spawn_blocking(move || (canvas::Preview::decode(&bytes), gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(bytes)).ok())).await;
                let Ok((small, tex)) = got else { continue };
                // The run's real output may have landed while this frame was decoding.
                if me.stop_btn.is_sensitive() {
                    if let Some(p) = small {
                        me.show_live_preview(node.as_deref(), p);
                    }
                    if let Some(t) = tex {
                        me.show_texture(&t, "live preview");
                        if me.d2.active() {
                            me.d2.frame(&t);
                        }
                    }
                }
            }
            NEXT.with_borrow_mut(|n| n.0 = false);
        });
    }

    fn show_live_preview(&self, node: Option<&str>, frame: canvas::Preview) {
        let Some(id) = node else { return };
        let Some(doc) = self.run_doc.borrow().as_ref().and_then(|w| w.upgrade()) else { return };
        let key = format!("live:{id}");
        let canvas = doc.borrow().canvas.clone();
        canvas.put_image(&key, frame);
        // Remembered like a real output, so a re-render (bypass, edit…) restores the frame.
        doc.borrow_mut().outputs.insert(id.to_owned(), vec![key.clone()]);
        canvas.set_node_images(id, vec![key]);
    }

    /// Full-size image over the dimmed workspace (`reference/Image Preview.png`): the picture
    /// floats on a scrim added to the window's overlay; a click anywhere off the picture and its
    /// buttons closes it. The file name sits outside the picture (`ComfyGNOME.PreviewCaption`).
    /// Selects the queue sidebar row of run `id` (alone) and scrolls it into view, without
    /// taking focus — the lightbox keeps its keys.
    fn highlight_queue_row(&self, id: &str) {
        let list = &self.queue_list;
        let mut i = 0;
        while let Some(row) = list.row_at_index(i) {
            i += 1;
            if row.widget_name() != id {
                continue;
            }
            list.unselect_all();
            list.select_row(Some(&row));
            let sw = list.ancestor(gtk::ScrolledWindow::static_type()).and_downcast::<gtk::ScrolledWindow>();
            if let (Some(sw), Some(b)) = (sw, row.compute_bounds(list)) {
                let adj = sw.vadjustment();
                let (top, bot) = (b.y() as f64, (b.y() + b.height()) as f64);
                if top < adj.value() {
                    adj.set_value(top);
                } else if bot > adj.value() + adj.page_size() {
                    adj.set_value(bot - adj.page_size());
                }
            }
            return;
        }
    }

    fn show_lightbox(&self, items: &[(String, String)], start: usize) {
        self.show_lightbox_jobs(Rc::new(vec![(items.to_vec(), start, String::new())]), 0)
    }

    /// `jobs`: one (pictures, first shown) per queue run. Left / Right step through a run's
    /// pictures (the "1/N"), Up / Down / the wheel / the ▲ ▼ buttons move to another run.
    fn show_lightbox_jobs(&self, jobs: Rc<Vec<Job>>, job_start: usize) {
        let client = self.client.borrow().clone();
        let Some(host) = self.root.ancestor(gtk::Overlay::static_type()).and_downcast::<gtk::Overlay>() else { return };
        let Some((first, start, _)) = jobs.get(job_start).filter(|j| !j.0.is_empty()).cloned() else { return };
        let job = Rc::new(std::cell::Cell::new(job_start));
        static CSS: std::sync::Once = std::sync::Once::new();
        CSS.call_once(|| {
            let css = gtk::CssProvider::new();
            css.load_from_string(".cg-scrim { background: rgba(0,0,0,0.72); } .cg-scrim .cg-cap { color: white; font-weight: 600; }");
            if let Some(d) = gtk::gdk::Display::default() {
                gtk::style_context_add_provider_for_display(&d, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
            }
        });

        let at = Rc::new(std::cell::Cell::new(start.min(first.len() - 1)));
        let items = Rc::new(RefCell::new(first));
        let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).can_shrink(true).hexpand(true).vexpand(true).build();
        let video = gtk::Video::builder().autoplay(true).hexpand(true).vexpand(true).build();
        video.set_loop(true);
        let stack = gtk::Stack::new();
        stack.add_named(&pic, Some("pic"));
        stack.add_named(&video, Some("video"));
        // Bytes of the picture on show: what compare / crop / paint work from.
        let cur: Rc<RefCell<Option<Vec<u8>>>> = Rc::default();
        let tools = gtk::Box::builder().halign(gtk::Align::Center).spacing(6).css_classes(["linked"]).build();
        let caption = gtk::Label::builder().halign(gtk::Align::Center).css_classes(["cg-cap"]).ellipsize(gtk::pango::EllipsizeMode::Middle).build();

        // `gen` drops a decode that finished after the user already flipped to the next image.
        let gen = Rc::new(std::cell::Cell::new(0u32));
        let load: Rc<dyn Fn()> = {
            let (client, pic, caption, gen, items, at) =
                (client.clone(), pic.clone(), caption.clone(), gen.clone(), items.clone(), at.clone());
            let (video, stack, cur, tools) = (video.clone(), stack.clone(), cur.clone(), tools.clone());
            Rc::new(move || {
                let n = gen.get().wrapping_add(1);
                gen.set(n);
                let i = at.get();
                let (name, query) = items.borrow()[i].clone();
                let n_items = items.borrow().len();
                caption.set_text(&format!("{name} - {}/{n_items}", i + 1));
                let (client, pic, caption, gen) = (client.clone(), pic.clone(), caption.clone(), gen.clone());
                let (video, stack, cur, tools) = (video.clone(), stack.clone(), cur.clone(), tools.clone());
                video.set_file(None::<&gio::File>);
                glib::spawn_future_local(async move {
                    // Stills decode in the worker too: a full-size render took a main-loop frame or more.
                    let av = matches!(api::media_kind(&name), api::Kind::Video | api::Kind::Audio);
                    let q2 = query.clone();
                    let got = gio::spawn_blocking(move || {
                        let b = match (q2.strip_prefix("file:"), client.as_ref()) {
                            (None, Some(c)) => view_retry(c, &q2),
                            _ => fetch_media(client.as_ref(), &q2),
                        };
                        b.map(|b| {
                            let tex = (!av && !maybe_animated(&b)).then(|| gtk::gdk::Texture::from_bytes(&glib::Bytes::from(&b[..])).ok()).flatten();
                            (b, tex)
                        })
                    });
                    match got.await {
                        Ok(Ok((bytes, tex))) => {
                            if gen.get() != n {
                                return;
                            }
                            if matches!(api::media_kind(&name), api::Kind::Video | api::Kind::Audio) {
                                // GStreamer wants a seekable file; keep it in the cache dir.
                                // One file per query: rewriting the path the previous clip's
                                // pipeline still reads (same name, another subfolder or a
                                // re-render) broke playback. Write aside, then rename in.
                                let dir = glib::user_cache_dir().join("comfy-gnome").join("view");
                                let tag = {
                                    use std::hash::{Hash, Hasher};
                                    let mut h = std::collections::hash_map::DefaultHasher::new();
                                    (&query, bytes.len()).hash(&mut h);
                                    h.finish()
                                };
                                let path = dir.join(format!("{tag:016x}-{}", name.replace('/', "_")));
                                if !path.exists() {
                                    prune_view_cache(&dir);
                                    let part = path.with_extension("part");
                                    if let Err(e) = std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&part, &bytes)).and_then(|_| std::fs::rename(&part, &path)) {
                                        return caption.set_text(&format!("{name}: {e}"));
                                    }
                                }
                                *cur.borrow_mut() = None;
                                tools.set_visible(false);
                                stack.set_visible_child_name("video");
                                video.set_file(Some(&gio::File::for_path(path)));
                                sync_video_audio(&video);
                                return;
                            }
                            stack.set_visible_child_name("pic");
                            tools.set_visible(true);
                            if let Some(t) = tex {
                                pic.set_paintable(Some(&t));
                            } else if !play_anim(&pic, &bytes, &gen, n) {
                                match gtk::gdk::Texture::from_bytes(&glib::Bytes::from(&bytes[..])) {
                                    Ok(tex) => pic.set_paintable(Some(&tex)),
                                    Err(e) => caption.set_text(&format!("{name}: {e}")),
                                }
                            }
                            *cur.borrow_mut() = Some(bytes);
                        }
                        Ok(Err(e)) => {
                            if gen.get() == n {
                                caption.set_text(&format!("{name}: {e}"));
                            }
                        }
                        Err(_) => {}
                    }
                });
            })
        };

        let step: Rc<dyn Fn(i32)> = {
            let (items, at, load) = (items.clone(), at.clone(), load.clone());
            Rc::new(move |d: i32| {
                let n = items.borrow().len() as i32;
                at.set(((at.get() as i32 + d).rem_euclid(n)) as usize);
                load();
            })
        };

        let overlay = gtk::Overlay::builder().child(&stack).vexpand(true).build();
        let nav = |icon: &str, halign: gtk::Align, d: i32, tip: &str| {
            let b = gtk::Button::builder()
                .icon_name(icon)
                .halign(halign)
                .valign(gtk::Align::Center)
                .margin_start(10)
                .margin_end(10)
                .tooltip_text(tip)
                .css_classes(["osd", "circular"])
                .build();
            let step = step.clone();
            b.connect_clicked(move |_| step(d));
            b
        };
        let prev = nav("cg-go-previous-symbolic", gtk::Align::Start, -1, "Previous image");
        let next = nav("cg-go-next-symbolic", gtk::Align::End, 1, "Next image");
        overlay.add_overlay(&prev);
        overlay.add_overlay(&next);
        // ▲ ▼: the previous / next queue run (only when opened from the queue), in their own
        // rows above and below the picture so they never cover it.
        let vnav = |icon: &str, tip: &str| {
            gtk::Button::builder()
                .icon_name(icon)
                .halign(gtk::Align::Center)
                .tooltip_text(tip)
                .css_classes(["osd", "circular"])
                .visible(jobs.len() > 1)
                .build()
        };
        let up = vnav("cg-pan-up-symbolic", "Previous queue item (Up)");
        let down = vnav("cg-pan-down-symbolic", "Next queue item (Down)");

        // Caption outside the picture, above or below per setting.
        let col = gtk::Box::builder().orientation(gtk::Orientation::Vertical).spacing(10).margin_top(24).margin_bottom(24).margin_start(48).margin_end(48).build();
        let above = settings::caption_above();
        if above {
            col.append(&caption);
        }
        col.append(&up);
        col.append(&overlay);
        col.append(&down);
        col.append(&tools);
        if !above {
            col.append(&caption);
        }
        let scrim = gtk::Box::builder().css_classes(["cg-scrim"]).focusable(true).hexpand(true).vexpand(true).build();
        scrim.append(&col);
        col.set_hexpand(true);

        // Compare / Crop / Paint work on the picture on show.
        let win = self.root.root().and_downcast::<gtk::Window>();
        let win_keys: Rc<std::cell::RefCell<Option<gtk::EventControllerKey>>> = Rc::default();
        let close: Rc<dyn Fn()> = {
            let (host, scrim, gen, video) = (host.clone(), scrim.clone(), gen.clone(), video.clone());
            let (win, win_keys) = (win.clone(), win_keys.clone());
            Rc::new(move || {
                gen.set(gen.get().wrapping_add(1)); // stops a running animation
                video.set_file(None::<&gio::File>);
                if let (Some(w), Some(k)) = (win.as_ref(), win_keys.borrow_mut().take()) {
                    w.remove_controller(&k);
                }
                host.remove_overlay(&scrim)
            })
        };
        let tool = |label: &str, tip: &str| {
            let b = gtk::Button::builder().label(label).tooltip_text(tip).css_classes(["osd"]).build();
            tools.append(&b);
            b
        };
        let (bc, bx, bp) = (
            tool("Compare", "Slide between this picture and the next one"),
            tool("Crop", "Cut a rectangle out of this picture"),
            tool("Paint", "Draw on this picture"),
        );
        // Copy: the picture on show, as a button, Ctrl+C and the right-click menu.
        let copy: Rc<dyn Fn()> = {
            let (me, items, at, stack) = (self.clone(), items.clone(), at.clone(), stack.clone());
            Rc::new(move || {
                if stack.visible_child_name().as_deref() == Some("pic") {
                    me.copy_image(&items.borrow()[at.get()].1);
                }
            })
        };
        {
            let (b, c) = (tool("Copy", "Copy this picture to the clipboard (Ctrl+C)"), copy.clone());
            b.connect_clicked(move |_| c());
            let (me, c, pic2) = (self.clone(), copy.clone(), pic.clone());
            let menu = gtk::GestureClick::builder().button(gtk::gdk::BUTTON_SECONDARY).build();
            menu.connect_pressed(move |g, _, x, y| {
                g.set_state(gtk::EventSequenceState::Claimed);
                let c = c.clone();
                me.show_menu(&pic2, x, y, vec![item_i("cg-edit-copy-symbolic", "Copy Image", true, move || c())]);
            });
            pic.add_controller(menu);
            // Drag it out. The dimmed backdrop steps aside so the canvas below can take the drop.
            let (items, at, pic2) = (items.clone(), at.clone(), pic.clone());
            let drag = self.picture_source(move |_, _| {
                let (name, q) = items.borrow().get(at.get()).cloned()?;
                Some((pictures::Dragged { name, query: Some(q), ..Default::default() }, pic2.paintable()))
            });
            let sc = scrim.clone();
            drag.connect_drag_begin(move |_, _| {
                sc.set_opacity(0.0);
                sc.set_can_target(false);
            });
            let sc = scrim.clone();
            drag.connect_drag_end(move |_, _, _| {
                sc.set_opacity(1.0);
                sc.set_can_target(true);
            });
            pic.add_controller(drag);
        }
        // Another run: its own pictures, from its cover; the 1/N controls follow its count.
        let step_job: Rc<dyn Fn(i32)> = {
            let (jobs, job, items, at, load) = (jobs.clone(), job.clone(), items.clone(), at.clone(), load.clone());
            let (prev, next, bc, me) = (prev.clone(), next.clone(), bc.clone(), self.clone());
            let sync = move |n: usize| {
                prev.set_visible(n > 1);
                next.set_visible(n > 1);
                bc.set_sensitive(n > 1);
            };
            sync(items.borrow().len());
            Rc::new(move |d: i32| {
                let n = jobs.len() as i32;
                if n < 2 {
                    return;
                }
                let j = (job.get() as i32 + d).rem_euclid(n) as usize;
                let (list, cover, id) = jobs[j].clone();
                if list.is_empty() {
                    return;
                }
                job.set(j);
                me.highlight_queue_row(&id);
                at.set(cover.min(list.len() - 1));
                sync(list.len());
                *items.borrow_mut() = list;
                load();
            })
        };
        for (b, d) in [(&up, -1), (&down, 1)] {
            let s = step_job.clone();
            b.connect_clicked(move |_| s(d));
        }
        // Scroll wheel: up / down a run, like the arrow keys.
        let wheel = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::DISCRETE);
        {
            let s = step_job.clone();
            wheel.connect_scroll(move |_, _, dy| {
                if dy != 0.0 {
                    s(if dy > 0.0 { 1 } else { -1 });
                }
                glib::Propagation::Stop
            });
        }
        scrim.add_controller(wheel);
        {
            let (items, at, cur, client, win) = (items.clone(), at.clone(), cur.clone(), client.clone(), win.clone());
            bc.connect_clicked(move |_| {
                let items = items.borrow();
                let (Some(a), n) = (cur.borrow().clone(), items.len()) else { return };
                let (an, bn) = (items[at.get()].0.clone(), items[(at.get() + 1) % n].0.clone());
                let q = items[(at.get() + 1) % n].1.clone();
                let (client, win) = (client.clone(), win.clone());
                glib::spawn_future_local(async move {
                    if let Ok(Ok(b)) = gio::spawn_blocking(move || fetch_media(client.as_ref(), &q)).await {
                        if let Err(e) = imgtools::compare(win.as_ref(), (&an, &a), (&bn, &b)) {
                            eprintln!("[compare] {e}");
                        }
                    }
                });
            });
        }
        // "Use in Workflow": the result becomes a Load Image node on the active tab.
        let place = {
            let me = self.clone();
            move |name: String, bytes: Vec<u8>| match me.active_doc() {
                Some(d) => me.place_image(&d, name, bytes),
                None => me.append_log("[image] open a workflow tab first"),
            }
        };
        let place = Rc::new(place);
        {
            let (items, at, cur, win, place, me) = (items.clone(), at.clone(), cur.clone(), win.clone(), place.clone(), self.clone());
            bx.connect_clicked(move |_| {
                let Some(b) = cur.borrow().clone() else { return };
                let place = place.clone();
                if let Err(e) = imgtools::crop(win.as_ref(), &items.borrow()[at.get()].0.clone(), &b, move |n, b| place(n, b)) {
                    me.append_log(&format!("[crop] {e}"));
                }
            });
        }
        {
            let (items, at, cur, win, place, me) = (items.clone(), at.clone(), cur.clone(), win.clone(), place.clone(), self.clone());
            bp.connect_clicked(move |_| {
                let Some(b) = cur.borrow().clone() else { return };
                let place = place.clone();
                if let Err(e) = imgtools::paint(win.as_ref(), &items.borrow()[at.get()].0.clone(), &b, move |n, b| place(n, b)) {
                    me.append_log(&format!("[paint] {e}"));
                }
            });
        }

        let click = gtk::GestureClick::new();
        {
            let (pic, scrim, close, stack, vid) = (pic.clone(), scrim.clone(), close.clone(), stack.clone(), video.clone());
            click.connect_pressed(move |_, _, x, y| {
                // The ◀ ▶ arrows and the tool buttons sit over the letterbox: never a close click.
                if on_button(scrim.upcast_ref(), x, y) {
                    return;
                }
                // Inside the drawn picture (Contain letterboxes the widget) = keep open.
                let video = stack.visible_child_name().as_deref() == Some("video");
                let (pic, paint) = if video { (stack.visible_child().unwrap(), vid.media_stream().map(|m| m.upcast::<gtk::gdk::Paintable>())) } else { (pic.clone().upcast(), pic.paintable()) };
                // Video: the whole widget counts (its transport controls sit in the letterbox).
                let inside = (video && scrim.compute_point(&pic, &gtk::graphene::Point::new(x as f32, y as f32)).is_some_and(|pt| pt.x() >= 0.0 && pt.y() >= 0.0 && pt.x() <= pic.width() as f32 && pt.y() <= pic.height() as f32)) || paint.zip(scrim.compute_point(&pic, &gtk::graphene::Point::new(x as f32, y as f32))).is_some_and(|(p, pt)| {
                    let (px, py) = (pt.x() as f64, pt.y() as f64);
                    let (iw, ih) = (p.intrinsic_width() as f64, p.intrinsic_height() as f64);
                    let (aw, ah) = (pic.width() as f64, pic.height() as f64);
                    if iw <= 0.0 || ih <= 0.0 {
                        return false;
                    }
                    let k = (aw / iw).min(ah / ih);
                    let (dw, dh) = (iw * k, ih * k);
                    (px - (aw - dw) / 2.0).abs() <= dw / 2.0 && (py - (ah - dh) / 2.0).abs() <= dh / 2.0
                });
                if !inside {
                    close();
                }
            });
        }
        scrim.add_controller(click);

        let keys = gtk::EventControllerKey::new();
        // Capture: the video's own transport controls get the focus and consume Esc there.
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let on_key: Rc<dyn Fn(gtk::gdk::Key) -> glib::Propagation> = {
            let (step, close, step_job) = (step.clone(), close.clone(), step_job.clone());
            Rc::new(move |key| match key {
                gtk::gdk::Key::Up => {
                    step_job(-1);
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Down => {
                    step_job(1);
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Left | gtk::gdk::Key::Page_Up => {
                    step(-1);
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Right | gtk::gdk::Key::Page_Down => {
                    step(1);
                    glib::Propagation::Stop
                }
                gtk::gdk::Key::Escape => {
                    close();
                    glib::Propagation::Stop
                }
                _ => glib::Propagation::Proceed,
            })
        };
        let k1 = on_key.clone();
        keys.connect_key_pressed(move |_, key, _, _| k1(key));
        scrim.add_controller(keys);
        // And on the window: a click on the video moves the focus out of the scrim's subtree.
        let wkeys = gtk::EventControllerKey::new();
        wkeys.set_propagation_phase(gtk::PropagationPhase::Capture);
        wkeys.connect_key_pressed(move |_, key, _, m| {
            // Here, not on the scrim: the canvas below may still hold the focus and copy nodes.
            if matches!(key, gtk::gdk::Key::c | gtk::gdk::Key::C) && m.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
                copy();
                return glib::Propagation::Stop;
            }
            on_key(key)
        });
        if let Some(w) = win.as_ref() {
            w.add_controller(wkeys.clone());
        }
        win_keys.replace(Some(wkeys));
        host.add_overlay(&scrim);
        scrim.grab_focus();
        load();
    }

    /// Interrupt whatever is running now.
    fn interrupt(&self) {
        let Some(client) = self.client.borrow().clone() else { return };
        self.append_log("[queue] interrupt");
        let me = self.clone();
        glib::spawn_future_local(async move {
            match gio::spawn_blocking(move || client.interrupt()).await {
                Ok(Ok(())) => {}
                Ok(Err(e)) => me.append_log(&format!("[queue] {e}")),
                Err(_) => {}
            }
        });
    }

    /// Fetch the user's workflow list (silent when not connected).
    fn refresh_workflows(&self) {
        let Some(client) = self.client.borrow().clone() else { return };
        if !self.online.get() { return }
        let me = self.clone();
        glib::spawn_future_local(async move {
            // Bookmarks come from workflows/.index.json; read once (later edits are local).
            let first = me.files.borrow().is_empty();
            let c2 = client.clone();
            match gio::spawn_blocking(move || {
                let favs = if first {
                    c2.workflow_json(".index.json").ok().and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok()).map(|v| {
                        v["favorites"].as_array().into_iter().flatten().filter_map(|f| f.as_str().map(str::to_owned)).collect::<Vec<_>>()
                    })
                } else {
                    None
                };
                client.workflows().map(|f| (f, favs))
            })
            .await
            {
                Ok(Ok((files, favs))) => {
                    if let Some(f) = favs {
                        *me.bookmarks.borrow_mut() = f.into_iter().collect();
                    }
                    me.set_workflow_list(files)
                }
                Ok(Err(e)) => me.append_log(&format!("[workflows] {e}")),
                Err(_) => me.append_log("[workflows] worker panicked"),
            }
        });
    }

    fn set_workflow_list(&self, mut files: Vec<String>) {
        files.retain(|f| f.ends_with(".json") && !f.starts_with('.') && !f.contains("/."));
        files.sort_by_key(|f| f.to_lowercase());
        let mut list = self.files.borrow_mut();
        list.clone_from(&files);
        drop(list);
        while let Some(row) = self.wf_list.row_at_index(0) {
            self.wf_list.remove(&row);
        }
        // Folders first, then files, each sorted case-insensitively (web sidebar order).
        let mut entries: Vec<(String, bool)> = Vec::new();
        let mut dirs = std::collections::BTreeSet::new();
        for f in &files {
            let mut acc = String::new();
            for part in f.split('/').rev().skip(1).collect::<Vec<_>>().into_iter().rev() {
                if !acc.is_empty() { acc.push('/') }
                acc.push_str(part);
                dirs.insert(acc.clone());
            }
        }
        entries.extend(dirs.into_iter().map(|d| (d, true)));
        entries.extend(files.iter().map(|f| (f.clone(), false)));
        let key = |(p, dir): &(String, bool)| -> Vec<(bool, String)> {
            let parts: Vec<&str> = p.split('/').collect();
            let n = parts.len();
            parts.iter().enumerate().map(|(i, s)| (i + 1 == n && !dir, s.to_lowercase())).collect()
        };
        entries.sort_by_key(key);
        let open = self.wf_open.borrow();
        for (p, dir) in &entries {
            let depth = p.matches('/').count() as i32;
            let name = p.rsplit('/').next().unwrap_or(p);
            let row = adw::ActionRow::builder().title(glib::markup_escape_text(name.trim_end_matches(".json"))).build();
            row.set_margin_start(depth * 14);
            if *dir {
                let icon = if open.contains(p) { "cg-lucide-chevron-down-symbolic" } else { "cg-lucide-chevron-right-symbolic" };
                row.add_prefix(&gtk::Image::from_icon_name(icon));
                row.add_prefix(&gtk::Image::from_icon_name("cg-folder-symbolic"));
                row.set_widget_name(&format!("dir:{p}"));
            } else {
                if self.bookmarks.borrow().contains(p) {
                    row.add_prefix(&gtk::Image::from_icon_name("cg-starred-symbolic"));
                }
                row.set_tooltip_text(Some(p));
                row.set_widget_name(p);
            }
            if !*dir {
                let (me, r) = (self.clone(), row.clone());
                let click = gtk::GestureClick::builder().button(3).build();
                click.connect_pressed(move |_, _, x, y| me.row_menu(r.upcast_ref(), x, y));
                row.add_controller(click);
            }
            self.wf_list.append(&row);
        }
        drop(open);
        self.wf_list.invalidate_filter();
        self.append_log(&format!("{} workflows", files.len()));
    }

    fn load_workflow(&self, file: String) {
        let Some(client) = self.client.borrow().clone() else { return };
        let me = self.clone();
        glib::spawn_future_local(async move {
            let f = file.clone();
            let wf = match gio::spawn_blocking(move || workflow::Workflow::from_str(&client.workflow_json(&f)?)).await {
                Ok(Ok(w)) => w,
                Ok(Err(e)) => return me.append_log(&format!("[workflow] {file}: {e}")),
                Err(_) => return me.append_log("[workflow] worker panicked"),
            };
            // Log the saved viewport: test harnesses need it to turn node positions
            // in the file into screen coordinates.
            let ds = &wf.raw["extra"]["ds"];
            me.append_log(&format!(
                "Opened {file}: {} nodes, {} links, {} subgraphs [ds {} {}]",
                wf.root.nodes.len(),
                wf.root.links.len(),
                wf.subgraphs.len(),
                ds["scale"],
                ds["offset"]
            ));
            me.open_workflow(file, wf);
        });
    }

    /// Show a workflow in its own tab (or switch to the tab that already has it).
    fn open_workflow(&self, file: String, wf: workflow::Workflow) {
        self.open_doc(file, wf, false);
    }

    fn handle_canvas_drop(&self, v: &glib::Value, local: Option<pictures::Dragged>, pos: (f64, f64)) {
        if let Some(d) = local {
            return self.drop_local(d, pos);
        }
        if let Ok(list) = v.get::<gtk::gdk::FileList>() {
            for f in list.files() {
                self.open_dropped_at(&f, pos);
            }
        } else {
            self.drop_value(v, pos);
        }
    }

    fn open_doc(&self, file: String, wf: workflow::Workflow, temp: bool) {
        if let Some(doc) = self.docs.borrow().iter().find(|d| d.borrow().file == file).cloned() {
            let page = doc.borrow().page.clone();
            self.tabs.set_selected_page(&page);
            return;
        }
        let canvas = canvas::Canvas::new();
        if let Some(c) = self.client.borrow().as_ref() {
            canvas.set_api_base(c.base_url());
        }
        // One target for both payloads: a file from the file manager (GdkFileList) or a picture
        // dragged inside the app (see `pictures`). Two separate targets let the String one swallow
        // the drop before the FileList one saw it.
        let drop = gtk::DropTarget::new(glib::Type::INVALID, gtk::gdk::DragAction::COPY);
        drop.set_types(&[gtk::gdk::FileList::static_type(), gtk::gdk::Texture::static_type(), String::static_type()]);
        let (me2, c2) = (self.clone(), canvas.clone());
        drop.connect_drop(move |_, v, x, y| {
            let (zoom, off) = c2.view();
            let pos = ((x - off.0) / zoom, (y - off.1) / zoom);
            let ok = v.get::<gtk::gdk::FileList>().is_ok_and(|l| !l.files().is_empty())
                || v.get::<gtk::gdk::Texture>().is_ok()
                || v.get::<String>().is_ok_and(|s| s.trim_start().starts_with("http") || s.trim_start().starts_with("file://"));
            if ok {
                // Read now: the drag is over by the time the deferred part runs.
                let (me, v, local) = (me2.clone(), v.clone(), pictures::local());
                tabmenu::defer(move || me.handle_canvas_drop(&v, local, pos));
            }
            ok
        });
        canvas.area.add_controller(drop);
        // Drag the picture inside a node out: to another node or any other program.
        let c2 = canvas.clone();
        canvas.area.add_controller(self.picture_source(move |x, y| {
            let (node, key, thumb) = c2.picture_at(x, y)?;
            let name = key.split('&').find_map(|p| p.strip_prefix("filename=")).and_then(|n| glib::Uri::unescape_string(n, None::<&str>))?.to_string();
            Some((pictures::Dragged { name, query: Some(key), node: Some(node), ..Default::default() }, thumb.map(|t| t.upcast())))
        }));
        // The floating selection toolbox sits over the canvas, so the page is an overlay.
        let overlay = gtk::Overlay::new();
        overlay.set_child(Some(&canvas.area));
        let page = self.tabs.append(&overlay);
        page.set_title(&tabmenu::stem(&file));
        page.set_tooltip(if temp { "Unsaved (temporary) workflow" } else { &file });
        let doc: DocRef = Rc::new(RefCell::new(Doc {
            file,
            wf,
            path: Vec::new(),
            canvas: canvas.clone(),
            page: page.clone(),
            // Unedited docs (temp or not) close silently, like upstream `isModified`.
            dirty: false,
            temp,
            outputs: Default::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            rendered: Vec::new(),
            snap: Value::Null,
            blank: true,
            stale: false,
            view: None,
            session: None,
            edits: 0,
        }));
        {
            let mut d = doc.borrow_mut();
            d.snap = snapshot(&d.wf);
        }
        {
            let (always, grid) = *self.snap.borrow();
            canvas.set_snap(always, grid);
            canvas.set_link_mode(self.link_mode.get());
        }
        self.docs.borrow_mut().push(doc.clone());
        {
            // Double-click: subgraph instance → drill in; empty space → Add Node search.
            let me = self.clone();
            let weak = Rc::downgrade(&doc);
            canvas.connect_activate(move |id, pos| {
                if let Some(d) = weak.upgrade() {
                    if id.is_empty() {
                        me.add_node_dialog(&d, pos, None);
                    } else {
                        me.open_node(&d, id);
                    }
                }
            });
            let me = self.clone();
            let weak = Rc::downgrade(&doc);
            canvas.connect_rename(move |id, t| {
                if let Some(d) = weak.upgrade() {
                    me.set_title(&d, id, t);
                }
            });
            let me = self.clone();
            let weak = Rc::downgrade(&doc);
            canvas.connect_group_rename(move |gi, t| {
                if let Some(d) = weak.upgrade() {
                    me.rename_group(&d, gi, t);
                }
            });
            // Right click: node / group / canvas menu.
            let me = self.clone();
            let weak = Rc::downgrade(&doc);
            canvas.connect_context(move |x, y, hit| {
                if let Some(d) = weak.upgrade() {
                    me.context_menu(&d, x, y, hit);
                }
            });
            // Widget edits go straight into the model.
            let me = self.clone();
            let weak = Rc::downgrade(&doc);
            canvas.connect_widget(move |id, key, v, structural| {
                if let Some(d) = weak.upgrade() {
                    me.on_widget(&d, id, key, v, structural);
                }
            });
            // A wire dropped on empty canvas: same picker as double-click, filtered to
            // nodes with a compatible socket, and connected when picked.
            let me = self.clone();
            let weak = Rc::downgrade(&doc);
            canvas.connect_link_menu(move |id, slot, out, ty, pos| {
                if let Some(d) = weak.upgrade() {
                    me.add_node_dialog(&d, pos, Some((id.to_owned(), slot, out, ty.to_owned())));
                }
            });
            // Any model change marks the tab dirty (and keeps the model current).
            let me = self.clone();
            let weak = Rc::downgrade(&doc);
            canvas.connect_change(move || {
                if let Some(d) = weak.upgrade() {
                    let inputs = |d: &DocRef| {
                        let d = d.borrow();
                        d.path.last().and_then(|p| d.wf.subgraphs.get(p)).map(|s| (s.inputs.len(), s.outputs.len())).unwrap_or_default()
                    };
                    let before = inputs(&d);
                    me.set_dirty(&d, true); // sync may grow a subgraph's inputs
                    if inputs(&d) != before {
                        // Show the new socket and move the add-slot down — after the gesture that
                        // fired this has finished: rebuilding the scene inside its drag-end left the
                        // canvas' drag gesture dead (no more pans or node moves).
                        let (me, weak) = (me.clone(), Rc::downgrade(&d));
                        glib::idle_add_local_once(move || {
                            if let Some(d) = weak.upgrade() {
                                me.refresh_doc(&d);
                            }
                        });
                    }
                }
            });
        }
        if !self.restoring.get() {
            self.render_doc(&doc);
            self.rebase(&doc);
        }
        self.tabs.set_selected_page(&page);
        self.schedule_session();
    }

    /// Show the extensions' mirror (the implant) this tab's graph if it's the one on
    /// screen, so their hooks see every edit as in the web UI.
    fn mirror(&self, doc: &DocRef) {
        if self.active_doc().is_some_and(|a| Rc::ptr_eq(&a, doc)) {
            let d = doc.borrow();
            crate::implant::sync(&mirror_key(doc, &d), workflow::graph_json(graph_ref(&d)));
        }
    }

    /// Extension hooks changed nodes of the mirrored tab (Impact's Switch grew `input2`,
    /// LoRA Manager rewrote its list …): take that into the model and redraw.
    fn on_hooks(&self, key: &str, delta: &Value) {
        let Some(doc) = self.docs.borrow().iter().find(|d| mirror_key(d, &d.borrow()) == key).cloned() else { return };
        let t0 = std::time::Instant::now();
        self.checkpoint(&doc); // canvas state first; anything new goes to the mirror before this lands
        {
            let mut d = doc.borrow_mut();
            workflow::apply_hooks(graph_mut(&mut d), delta);
            graph_view::fit_instance_outputs(&mut d.wf);
            crate::implant::applied(key, workflow::graph_json(graph_ref(&d)));
        }
        self.render_doc(&doc);
        if self.settling() {
            // The extensions re-ran on an undone/redone (or just opened) graph: their
            // answer is part of that state.
            self.rebase(&doc);
        } else {
            self.set_dirty(&doc, true);
        }
        if std::env::var_os("CG_IMPLANT_DEBUG").is_some() {
            eprintln!("[implant] on_hooks took {:?}", t0.elapsed());
        }
    }

    /// A canvas widget changed (or a button was pressed): write it to the model.
    fn on_widget(&self, doc: &DocRef, id: &str, key: &str, v: serde_json::Value, structural: bool) {
        if let Some(i) = key.strip_prefix("upload:").and_then(|i| i.parse::<usize>().ok()) {
            self.upload_image(doc, id, i.saturating_sub(1));
            return;
        }
        if key == "ere" {
            return self.on_ere(doc, id, v);
        }
        if self.on_bbox(doc, id, key, v.clone()) {
            return;
        }
        if structural {
            self.sync_doc(doc); // re-render rebuilds from the model: keep moves and wires
        }
        let first = self.registry.borrow().get("LoraLoader").and_then(|d| d.inputs.iter().find(|i| i.name == "lora_name")).and_then(|i| match &i.kind {
            registry::Kind::Combo(o) => o.first().cloned(),
            _ => None,
        });
        let ok = {
            let mut d = doc.borrow_mut();
            let path = d.path.clone();
            graph_view::apply_widget(&mut d.wf, &path, id, key, v, &first.unwrap_or_default())
        };
        if !ok {
            return;
        }
        if structural {
            self.edited(doc);
            return;
        }
        let tag = format!("{:p}/{id}/{key}", Rc::as_ptr(doc));
        let again = self.last_edit.borrow().as_ref().is_some_and(|(t, at)| *t == tag && at.elapsed() < Duration::from_secs(1));
        if again {
            // Same widget again: the step already on the undo stack covers this too.
            self.sync_doc(doc);
            {
                let mut d = doc.borrow_mut();
                d.snap = snapshot(&d.wf);
                d.redo.clear();
            }
            self.mirror(doc);
            self.schedule_session();
        } else {
            self.set_dirty(doc, true);
        }
        *self.last_edit.borrow_mut() = Some((tag, std::time::Instant::now()));
    }

    /// Pick a local image, upload it to ComfyUI's input folder and point `widgets_values[idx]` at it.
    fn upload_image(&self, doc: &DocRef, id: &str, idx: usize) {
        let (me, doc, id) = (self.clone(), doc.clone(), id.to_owned());
        self.pick_and_upload(move |value| me.on_widget(&doc, &id, &idx.to_string(), serde_json::Value::from(value), true));
    }

    /// File dialog → `/upload/image` → `done(widget value)`.
    fn pick_and_upload(&self, done: impl Fn(String) + 'static) {
        let Some(client) = self.client.borrow().clone() else {
            self.append_log("[upload] not connected");
            return;
        };
        let me = self.clone();
        let done = Rc::new(done);
        let dialog = gtk::FileDialog::builder().title("Choose an image to upload").build();
        let parent = self.tabs.root().and_downcast::<gtk::Window>();
        dialog.open(parent.as_ref(), gio::Cancellable::NONE, move |res| {
            let Some(path) = res.ok().and_then(|f| f.path()) else { return };
            let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            let (me, done) = (me.clone(), done.clone());
            glib::spawn_future_local(async move {
                let up = gio::spawn_blocking(move || -> Result<String, String> {
                    let bytes = std::fs::read(&path).map_err(|e| e.to_string())?;
                    client.upload_image(&name, &bytes)
                })
                .await;
                match up {
                    Ok(Ok(value)) => {
                        me.append_log(&format!("[upload] {value}"));
                        done(value);
                    }
                    Ok(Err(e)) => me.append_log(&format!("[upload] {e}")),
                    Err(_) => me.append_log("[upload] worker panicked"),
                }
            });
        });
    }

    /// The active tab, or a fresh empty workflow when nothing is open — dropping a picture or
    /// picking a node from the library should not need a pre-opened file.
    fn doc_or_blank(&self, name: &str) -> Option<DocRef> {
        if let Some(d) = self.active_doc() {
            return Some(d);
        }
        let blank = serde_json::json!({"nodes": [], "links": [], "groups": []});
        match workflow::Workflow::from_json(blank) {
            Ok(wf) => self.open_temp(name, wf),
            Err(e) => {
                self.append_log(&format!("[workflow] {e}"));
                return None;
            }
        }
        self.active_doc()
    }

    /// One rule for every dropped picture — file manager, MTB grid or queue row: a PNG carrying a
    /// ComfyUI `workflow` chunk opens that graph in a new tab, anything else is uploaded and lands
    /// as a preloaded native `LoadImage` node at the drop point (what the web UI does).
    pub(super) fn open_image_bytes(&self, name: &str, bytes: Vec<u8>, pos: (f64, f64)) {
        let stem = name.rsplit_once('.').map(|(s, _)| s.to_owned()).unwrap_or_else(|| name.to_owned());
        // Dropped onto Load Image (or any node with an upload widget) → fill that node.
        if let Some((doc, id, idx)) = self.upload_target(pos) {
            return self.load_into_node(&doc, id, idx, name.to_owned(), bytes);
        }
        if crate::pngmeta::is_png(&bytes) {
            let text = crate::pngmeta::workflow(&bytes);
            match text {
                Some(text) => {
                    let wf = serde_json::from_str(&text)
                        .map_err(|e| e.to_string())
                        .and_then(|v| workflow::Workflow::from_json(v).map_err(|e| e.to_string()));
                    match wf {
                        Ok(wf) => self.open_temp(&stem, wf),
                        Err(e) => self.append_log(&format!("[drop] {stem}: {e}")),
                    }
                    return;
                }
                None => self.append_log(&format!("[drop] {stem}: no workflow metadata → Load Image")),
            }
        }
        let Some(doc) = self.doc_or_blank("dropped") else { return };
        self.place_image_at(&doc, name.to_owned(), bytes, pos);
    }

    /// Node under canvas point `pos` (active tab) with an image/video/audio upload widget:
    /// (doc, node id, widget index). Load Image, Load Image (as Mask), VHS loaders, ...
    fn upload_target(&self, pos: (f64, f64)) -> Option<(DocRef, String, usize)> {
        let doc = self.active_doc()?;
        let id = doc.borrow().canvas.node_at(pos)?;
        let idx = self.upload_slot(&doc, &id)?;
        Some((doc, id, idx))
    }

    /// Index of the upload widget of node `id`.
    fn upload_slot(&self, doc: &DocRef, id: &str) -> Option<usize> {
        let d = doc.borrow();
        let n = graph_ref(&d).node(id)?;
        let reg = self.registry.borrow();
        if n.ty == "ImageBBoxLayout" {
            // Hidden `image` string, not an image_upload combo; load_into_node also clears its mask.
            return graph_view::bbox_slots(n, &reg)?.get("image").map(|s| s.idx);
        }
        prompt::widget_slots(n, reg.get(&n.ty)?)
            .into_iter()
            .find(|s| s.role == prompt::Role::Value && ["image_upload", "video_upload", "audio_upload"].iter().any(|k| graph_view::truthy_opt(&s.input, k)))
            .map(|s| s.idx)
    }

    /// Upload `bytes` and point widget `idx` of the existing node `id` at them.
    fn load_into_node(&self, doc: &DocRef, id: String, idx: usize, name: String, bytes: Vec<u8>) {
        let Some(client) = self.client.borrow().clone() else { return self.append_log("[image] not connected") };
        if self.bbox_slots_pub(doc, &id) && matches!(api::media_kind(&name), api::Kind::Video | api::Kind::Audio) {
            return self.append_log(&format!("[drop] {name}: Image BBox Layout takes pictures only"));
        }
        let (me, doc) = (self.clone(), doc.clone());
        glib::spawn_future_local(async move {
            match gio::spawn_blocking(move || client.upload_image(&name, &bytes)).await {
                Ok(Ok(stored)) => {
                    me.append_log(&format!("[image] uploaded {stored} → node {id}"));
                    if me.bbox_slots_pub(&doc, &id) {
                        return me.bbox_set_image(&doc, &id, stored);
                    }
                    me.on_widget(&doc, &id, &idx.to_string(), Value::from(stored), true);
                }
                Ok(Err(e)) => me.append_log(&format!("[image] {e}")),
                Err(_) => me.append_log("[image] upload worker panicked"),
            }
        });
    }

    /// A picture dragged out of the queue (its bytes live on the backend, not on disk).
    fn drop_backend_image(&self, name: String, query: String, pos: (f64, f64)) {
        let Some(client) = self.client.borrow().clone() else {
            return self.append_log("[drop] not connected");
        };
        let me = self.clone();
        glib::spawn_future_local(async move {
            match gio::spawn_blocking(move || client.view_query(&query)).await {
                Ok(Ok(bytes)) => me.open_image_bytes(&name, bytes, pos),
                Ok(Err(e)) => me.append_log(&format!("[drop] {name}: {e}")),
                Err(_) => me.append_log("[drop] image worker panicked"),
            }
        });
    }

    /// Upload picture bytes and drop a preloaded native `LoadImage` node at `pos` in `doc`.
    fn place_image_at(&self, doc: &DocRef, name: String, bytes: Vec<u8>, pos: (f64, f64)) {
        let Some(client) = self.client.borrow().clone() else {
            return self.append_log("[image] not connected");
        };
        let (me, doc) = (self.clone(), doc.clone());
        glib::spawn_future_local(async move {
            let up = gio::spawn_blocking(move || client.upload_image(&name, &bytes)).await;
            match up {
                Ok(Ok(stored)) => {
                    me.append_log(&format!("[image] uploaded {stored} → Load Image"));
                    me.create_node(&doc, "LoadImage", pos);
                    let id = doc.borrow().canvas.selected().first().cloned();
                    if let Some(id) = id {
                        me.on_widget(&doc, &id, "0", Value::from(stored), true);
                    }
                }
                Ok(Err(e)) => me.append_log(&format!("[image] {e}")),
                Err(_) => me.append_log("[image] upload worker panicked"),
            }
        });
    }

    /// Same, but in the middle of the visible canvas.
    fn place_image(&self, doc: &DocRef, name: String, bytes: Vec<u8>) {
        let canvas = doc.borrow().canvas.clone();
        let (zoom, off) = canvas.view();
        let pos = (
            ((canvas.area.width() as f64 / 2.0 - off.0) / zoom - 110.0).max(0.0),
            ((canvas.area.height() as f64 / 2.0 - off.1) / zoom - 70.0).max(0.0),
        );
        self.place_image_at(doc, name, bytes, pos);
    }

    /// Queue row "Open in New Workflow": a fresh tab holding a `LoadImage` node that shows the
    /// finished picture — the same thing a dropped file produces, fetched from the server.
    fn open_image_in_new_workflow(&self, img: &api::OutputImage) {
        let Some(client) = self.client.borrow().clone() else {
            return self.append_log("[queue] not connected");
        };
        let blank = serde_json::json!({"nodes": [], "links": [], "groups": []});
        let Ok(wf) = workflow::Workflow::from_json(blank) else { return };
        self.open_temp(&img.filename, wf);
        let Some(doc) = self.active_doc() else { return };
        let (me, q, name) = (self.clone(), img.query(), img.filename.clone());
        glib::spawn_future_local(async move {
            match gio::spawn_blocking(move || client.view_query(&q)).await {
                Ok(Ok(bytes)) => me.place_image(&doc, name, bytes),
                Ok(Err(e)) => me.append_log(&format!("[queue] {e}")),
                Err(_) => me.append_log("[queue] preview worker panicked"),
            }
        });
    }

    /// Queue row "Open Item Location": reveal the picture in the desktop's file manager.
    /// Flatpak builds cannot see the host's `~/ComfyUI`, so the host is asked to do it.
    fn open_item_location(&self, img: &api::OutputImage) {
        let Some(root) = self.root_dir.borrow().clone() else {
            return self.append_log("[queue] no ComfyUI folder known — set it in Settings");
        };
        let kind = if img.kind.is_empty() { "output" } else { img.kind.as_str() };
        let dir = root.join(kind).join(&img.subfolder);
        let file = dir.join(&img.filename);
        let script = format!(
            "f={f}; d={d}; for m in nautilus dolphin; do command -v $m >/dev/null 2>&1 && exec $m --select \"$f\"; done; command -v thunar >/dev/null 2>&1 && exec thunar \"$d\"; exec xdg-open \"$d\"",
            f = shq(&file.to_string_lossy()),
            d = shq(&dir.to_string_lossy()),
        );
        let mut argv: Vec<std::ffi::OsString> = Vec::new();
        if backend::in_flatpak() {
            argv.extend(["flatpak-spawn", "--host"].map(Into::into));
        }
        argv.extend(["sh", "-c"].map(Into::into));
        argv.push(script.into());
        let argv: Vec<&std::ffi::OsStr> = argv.iter().map(|a| a.as_os_str()).collect();
        match gio::SubprocessLauncher::new(gio::SubprocessFlags::NONE).spawn(&argv) {
            Ok(sub) => {
                glib::spawn_future_local(async move {
                    let _ = sub.wait_future().await;
                });
            }
            Err(e) => self.append_log(&format!("[queue] could not open the folder: {e}")),
        }
    }

    /// Fetch previews the canvas wants but has not got (LoadImage thumbnails).
    fn load_images(&self, doc: &DocRef) {
        let Some(client) = self.client.borrow().clone() else { return };
        let canvas = doc.borrow().canvas.clone();
        for key in canvas.missing_images() {
            let (client, canvas) = (client.clone(), canvas.clone());
            glib::spawn_future_local(async move {
                let q = key.clone();
                let got = gio::spawn_blocking(move || {
                    // Videos have no texture decoder: the node shows the clip's first frame.
                    let video = q.split('&').find_map(|p| p.strip_prefix("filename=")).is_some_and(|f| api::media_kind(f) == api::Kind::Video);
                    let b = if video { video_frame_view(&client, &q) } else { view_retry(&client, &q) }?;
                    Ok::<_, String>(canvas::Preview::decode(&b))
                })
                .await;
                match got {
                    Ok(Ok(p)) => {
                        // Undecodable stays "loading": asking again would not help.
                        if let Some(p) = p {
                            canvas.put_image(&key, p);
                        }
                    }
                    // Not cached as "loading" forever: the next render asks again.
                    _ => canvas.forget_image(&key),
                }
            });
        }
    }

    /// Double-click: drill into a subgraph instance.
    fn open_node(&self, doc: &DocRef, id: &str) {
        let ty = {
            let d = doc.borrow_mut();
            let graph = d.path.last().and_then(|p| d.wf.subgraphs.get(p)).map(|s| &s.graph).unwrap_or(&d.wf.root);
            match graph.node(id) {
                Some(n) if d.wf.subgraphs.contains_key(&n.ty) => n.ty.clone(),
                _ => return,
            }
        };
        doc.borrow_mut().path.push(ty);
        self.render_doc(doc);
    }

    /// Breadcrumb: workflow name, then one clickable crumb per open subgraph. Clicking an
    /// ancestor leaves the subgraphs below it; the active crumb opens the subgraph menu.
    fn show_trail(&self, doc: &DocRef) {
        while let Some(c) = self.crumbs.first_child() {
            self.crumbs.remove(&c);
        }
        let (file, path, names): (String, Vec<String>, Vec<String>) = {
            let d = doc.borrow();
            (d.file.clone(), d.path.clone(), d.path.iter().map(|p| d.wf.subgraphs[p].name.clone()).collect())
        };
        let home = gtk::Button::builder()
            .label(tabmenu::stem(&file))
            .tooltip_text(&file)
            .css_classes(["flat"])
            .build();
        // Long names must not squeeze the sidebar / window title out of the header.
        if let Some(l) = home.child().and_downcast::<gtk::Label>() {
            l.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
            l.set_max_width_chars(18);
        }
        home.connect_clicked({
            let (me, d) = (self.clone(), doc.clone());
            move |_| {
                d.borrow_mut().path.clear();
                me.render_doc(&d);
            }
        });
        self.crumbs.append(&home);
        for (i, name) in names.iter().enumerate() {
            let sep = gtk::Label::new(Some("›"));
            sep.add_css_class("dim-label");
            self.crumbs.append(&sep);
            let last = i + 1 == names.len();
            let b = gtk::Button::builder().label(if last { format!("{name}  ▾") } else { name.clone() }).css_classes(["flat"]).build();
            if let Some(l) = b.child().and_downcast::<gtk::Label>() {
                l.set_ellipsize(gtk::pango::EllipsizeMode::Middle);
                l.set_max_width_chars(if last { 30 } else { 16 });
            }
            if last {
                let (me, d, id) = (self.clone(), doc.clone(), path[i].clone());
                let bx = b.clone();
                b.connect_clicked(move |_| {
                    let (x, y) = (bx.width() as f64 / 2.0, bx.height() as f64);
                    let (me, d, id) = (me.clone(), d.clone(), id.clone());
                    me.show_menu(&bx, x, y, vec![
                        Entry::Item { label: "Rename".into(), danger: false, enabled: true, icon: Some("cg-document-edit-symbolic"), f: Box::new({ let (me, d, id) = (me.clone(), d.clone(), id.clone()); move || me.rename_subgraph(&d, &id) }) },
                        Entry::Line,
                        Entry::Item { label: "Clear Workflow".into(), danger: true, enabled: true, icon: Some("cg-edit-clear-all-symbolic"), f: Box::new({ let (me, d) = (me.clone(), d.clone()); move || me.clear_workflow(&d) }) },
                    ]);
                });
            } else {
                let (me, d, n) = (self.clone(), doc.clone(), i + 1);
                b.connect_clicked(move |_| {
                    d.borrow_mut().path.truncate(n);
                    me.render_doc(&d);
                });
            }
            self.crumbs.append(&b);
        }
        self.back.set_visible(!path.is_empty());
    }

    /// Rename the subgraph definition and every host node that instantiates it, like the web UI
    /// (`forEachSubgraphNode(node => node.title = title)`).
    fn rename_subgraph(&self, doc: &DocRef, id: &str) {
        let Some(cur) = doc.borrow().wf.subgraphs.get(id).map(|s| s.name.clone()) else { return };
        let (me, d, id) = (self.clone(), doc.clone(), id.to_owned());
        self.name_dialog("Rename Subgraph", "Rename", &cur, move |name| {
            {
                let mut dm = d.borrow_mut();
                let wf = &mut dm.wf;
                if let Some(sg) = wf.subgraphs.get_mut(&id) {
                    sg.name = name.clone();
                }
                let graphs = std::iter::once(&mut wf.root).chain(wf.subgraphs.values_mut().map(|s| &mut s.graph));
                for g in graphs {
                    for n in g.nodes.iter_mut().filter(|n| n.ty == id) {
                        n.title = Some(name.clone());
                    }
                }
            }
            me.render_doc(&d);
            me.set_dirty(&d, true);
        });
    }

    fn render_doc(&self, doc: &DocRef) {
        if doc.borrow().blank {
            // First look at this tab: the toolbars that float over its canvas.
            if let Some(ov) = doc.borrow().canvas.area.parent().and_downcast::<gtk::Overlay>() {
                ov.add_overlay(&self.selection_toolbar(doc));
                ov.add_overlay(&self.group_toolbar(doc));
            }
        }
        let depth_changed = {
            let mut d = doc.borrow_mut();
            d.touched();
            (d.blank, d.stale) = (false, false);
            let changed = d.rendered != d.path;
            d.rendered = d.path.clone();
            changed
        };
        let (canvas, nodes, links, groups, saved_view, reroutes) = {
            let d = doc.borrow();
            let def = d.path.last().and_then(|p| d.wf.subgraphs.get(p));
            let graph = def.map(|s| &s.graph).unwrap_or(&d.wf.root);
            let (nodes, links, groups) = graph_view::scene(&d.wf, graph, def, &self.registry.borrow());
            // Root graph: restore the viewport the web frontend saved (`extra.ds`).
            let saved_view = d
                .path
                .is_empty()
                .then(|| d.wf.raw["extra"]["ds"].as_object())
                .flatten()
                .and_then(|ds| {
                    let scale = ds.get("scale")?.as_f64()?;
                    let off = ds.get("offset")?.as_array()?;
                    // litegraph offset is in canvas units (see sync_doc).
                    Some((scale, (off.first()?.as_f64()? * scale, off.get(1)?.as_f64()? * scale)))
                });
            (d.canvas.clone(), nodes, links, groups, saved_view, graph.reroutes.clone())
        };
        self.show_trail(doc);
        // A re-render (widget edit, new socket, subgraph growth…) must not yank the view;
        // only the first draw of a freshly opened tab takes the file's saved viewport.
        let first = depth_changed || canvas.scene().0.is_empty();
        let view = canvas.view();
        canvas.set_graph(nodes, links, groups);
        canvas.set_reroutes(reroutes);
        match (first, saved_view) {
            (true, Some((zoom, off))) => canvas.set_view(zoom, off), // opened tab: file viewport
            (true, None) => {}                                        // new depth: keep the auto-fit
            (false, _) => canvas.set_view(view.0, view.1),             // edit: keep what you see
        }
        {
            let d = doc.borrow();
            if d.path.is_empty() {
                for (id, keys) in &d.outputs {
                    canvas.set_node_images(id, keys.clone());
                }
            }
        }
        self.load_images(doc);
        self.mirror(doc); // new tab, subgraph level, undo: the mirror follows
    }

    /// Re-run `scene()` for every tab (after `/object_info` arrives) without
    /// losing its viewport.
    /// Re-render every tab (new /object_info, row-shape settings). Real pending edits become
    /// a step first; what the re-render itself normalises (node sizes grown to fit newly
    /// known widgets …) is not an edit, so the snapshot is rebased after it.
    fn redraw_all(&self) {
        let docs: Vec<DocRef> = self.docs.borrow().clone();
        let shown = self.tabs.selected_page();
        for doc in &docs {
            if Some(&doc.borrow().page) != shown.as_ref() {
                doc.borrow_mut().stale = true; // `show_doc` does it when the tab is opened
                continue;
            }
            self.checkpoint(doc);
            let view = doc.borrow().canvas.view();
            self.render_doc(doc);
            doc.borrow().canvas.set_view(view.0, view.1);
            self.rebase(doc);
        }
    }

    /// The tab came to the front: draw it if that was put off. Building every restored tab at
    /// startup, and again when `/object_info` arrived, froze the window for seconds.
    fn show_doc(&self, doc: &DocRef) {
        let (blank, stale, view) = {
            let mut d = doc.borrow_mut();
            (d.blank, d.stale, d.view.take())
        };
        if !blank && !stale {
            return;
        }
        if !blank {
            self.checkpoint(doc);
        }
        let keep = if blank { view } else { Some(doc.borrow().canvas.view()) };
        self.render_doc(doc);
        if let Some((z, o)) = keep {
            doc.borrow().canvas.set_view(z, o);
        }
        self.rebase(doc);
    }

    /// Run `f` with the active tab and its current selection (no-op when empty).
    /// A text field has keyboard focus (Ctrl+A/C/V belong to it then).
    fn typing(&self) -> bool {
        self.root
            .root()
            .and_downcast::<gtk::Window>()
            .and_then(|w| gtk::prelude::GtkWindowExt::focus(&w))
            .is_some_and(|f| f.is::<gtk::Text>() || f.is::<gtk::Entry>() || f.is::<gtk::TextView>() || f.is::<webkit::WebView>())
    }

    fn with_selection(&self, f: impl Fn(&Self, &DocRef, &[String])) {
        let Some(doc) = self.active_doc() else { return };
        let mut ids = doc.borrow().canvas.selected();
        // Subgraph boundary pseudo-nodes ("Inputs"/"Outputs") are view-only: they are not
        // in the model, so editing them must be a no-op rather than a broken menu.
        {
            let d = doc.borrow();
            let g = graph_ref(&d);
            ids.retain(|id| g.nodes.iter().any(|n| &n.id == id));
        }
        if ids.is_empty() {
            self.append_log("nothing selected");
            return;
        }
        f(self, &doc, &ids);
    }

    /// Re-render from the model, keeping the viewport where it is.
    fn refresh_doc(&self, doc: &DocRef) {
        let view = doc.borrow().canvas.view();
        self.render_doc(doc);
        doc.borrow().canvas.set_view(view.0, view.1);
        // Keep keyboard shortcuts (Ctrl+S, Delete…) alive after a dialog or menu closes.
        doc.borrow().canvas.area.grab_focus();
    }

    fn edited(&self, doc: &DocRef) {
        self.refresh_doc(doc);
        self.set_dirty(doc, true);
    }

    fn is_bypassed(&self, doc: &DocRef, ids: &[String]) -> bool {
        let d = doc.borrow();
        graph_ref(&d).nodes.iter().any(|n| ids.contains(&n.id) && n.mode == workflow::MODE_BYPASS)
    }

    /// Toggle bypass (mode 4): the node is skipped when the prompt is built and its
    /// input is passed through to a matching output.
    fn bypass(&self, doc: &DocRef, ids: &[String]) {
        let off = self.is_bypassed(doc, ids);
        {
            let mut d = doc.borrow_mut();
            for n in graph_mut(&mut d).nodes.iter_mut().filter(|n| ids.contains(&n.id)) {
                n.mode = if off { 0 } else { workflow::MODE_BYPASS };
            }
        }
        self.edited(doc);
    }

    /// Toggle mute (mode 2): the node does not execute and its outputs go dark.
    fn mute(&self, doc: &DocRef, ids: &[String]) {
        let off = {
            let d = doc.borrow();
            graph_ref(&d).nodes.iter().any(|n| ids.contains(&n.id) && n.mode == workflow::MODE_NEVER)
        };
        {
            let mut d = doc.borrow_mut();
            for n in graph_mut(&mut d).nodes.iter_mut().filter(|n| ids.contains(&n.id)) {
                n.mode = if off { 0 } else { workflow::MODE_NEVER };
            }
        }
        self.edited(doc);
    }

    fn collapse(&self, doc: &DocRef, ids: &[String]) {
        let off = {
            let d = doc.borrow();
            graph_ref(&d).nodes.iter().any(|n| ids.contains(&n.id) && n.collapsed)
        };
        {
            let mut d = doc.borrow_mut();
            for n in graph_mut(&mut d).nodes.iter_mut().filter(|n| ids.contains(&n.id)) {
                n.collapsed = !off;
            }
        }
        self.edited(doc);
    }

    fn set_title(&self, doc: &DocRef, id: &str, title: String) {
        {
            let mut d = doc.borrow_mut();
            if let Some(n) = graph_mut(&mut d).nodes.iter_mut().find(|n| n.id == id) {
                n.title = if title.trim().is_empty() { None } else { Some(title) };
            }
        }
        self.edited(doc);
    }

    fn delete_nodes(&self, doc: &DocRef, ids: &[String]) {
        self.checkpoint(doc); // pending canvas edits land first, so the model is current
        {
            let mut d = doc.borrow_mut();
            let g = graph_mut(&mut d);
            let keep_all = graph_view::KEEP_ALL_LINKS.load(std::sync::atomic::Ordering::Relaxed);
            for id in ids {
                graph_view::delete_node_bridging(g, id, keep_all);
            }
        }
        doc.borrow().canvas.select(&[]);
        self.edited(doc);
    }

    fn duplicate_nodes(&self, doc: &DocRef, ids: &[String]) {
        let mut fresh = Vec::new();
        {
            let mut d = doc.borrow_mut();
            let g = graph_mut(&mut d);
            let originals: Vec<workflow::Node> = g.nodes.iter().filter(|n| ids.contains(&n.id)).cloned().collect();
            for mut n in originals {
                n.id = g.next_id();
                n.pos = (n.pos.0 + 30.0, n.pos.1 + 30.0);
                for i in &mut n.inputs {
                    i.link = None;
                }
                for o in &mut n.outputs {
                    o.links.clear();
                }
                fresh.push(n.id.clone());
                g.nodes.push(n);
            }
        }
        self.refresh_doc(doc);
        doc.borrow().canvas.select(&fresh);
        self.set_dirty(doc, true);
    }

    /// Group the selection (`at` = fixed rect for the canvas menu, else fit the nodes).
    fn add_group(&self, doc: &DocRef, ids: &[String], at: Option<(f64, f64)>) {
        let rect = {
            let d = doc.borrow();
            let sel: Vec<&workflow::Node> = graph_ref(&d).nodes.iter().filter(|n| ids.contains(&n.id)).collect();
            if let Some(p) = at {
                [p.0, p.1, 420.0, 260.0]
            } else if sel.is_empty() {
                [0.0, 0.0, 420.0, 260.0]
            } else {
                let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
                for n in sel {
                    b[0] = b[0].min(n.pos.0);
                    b[1] = b[1].min(n.pos.1 - 30.0);
                    b[2] = b[2].max(n.pos.0 + n.size.0);
                    b[3] = b[3].max(n.pos.1 + n.size.1);
                }
                [b[0] - 20.0, b[1] - 45.0, b[2] - b[0] + 40.0, b[3] - b[1] + 70.0]
            }
        };
        {
            let mut d = doc.borrow_mut();
            let g = graph_mut(&mut d);
            let title = format!("Group {}", g.groups.len() + 1);
            g.groups.push(workflow::Group { title, bounding: rect, color: Some("#3f789e".into()) });
        }
        self.edited(doc);
    }

    fn rename_group(&self, doc: &DocRef, gi: usize, title: String) {
        {
            let mut d = doc.borrow_mut();
            if let Some(g) = graph_mut(&mut d).groups.get_mut(gi) {
                g.title = title;
            }
        }
        self.edited(doc);
    }

    fn set_group_color(&self, doc: &DocRef, gi: usize, color: &str) {
        {
            let mut d = doc.borrow_mut();
            if let Some(g) = graph_mut(&mut d).groups.get_mut(gi) {
                g.color = Some(color.to_string());
            }
        }
        self.edited(doc);
    }

    /// Paint the selected nodes with `NODE_COLORS[i]` (None clears), like the web's color picker.
    fn set_node_color(&self, doc: &DocRef, ids: &[String], color: Option<usize>) {
        {
            let mut d = doc.borrow_mut();
            let g = graph_mut(&mut d);
            for n in g.nodes.iter_mut().filter(|n| ids.contains(&n.id)) {
                match color {
                    Some(i) => {
                        n.color = Some(NODE_COLORS[i].1.to_owned());
                        n.bgcolor = Some(NODE_COLORS[i].2.to_owned());
                    }
                    None => {
                        n.bgcolor = None;
                        n.color = None;
                    }
                }
            }
        }
        self.edited(doc);
    }

    /// Expose an inner widget as a subgraph input (frontend "Show input"). Every instance
    /// of the subgraph grows the socket, because the tab path names no single instance.
    fn promote_widget(&self, doc: &DocRef, host: &str, sg: &str, node: &str, widget: &str, seed: Value) {
        if self.append_proxy(doc, host, node, widget) {
            self.append_log(&format!("[subgraph] shown input \"{widget}\""));
            self.edited(doc);
            return;
        }
        let ty = self.promote_ty(doc, sg, node, widget, &seed);
        let res = {
            let mut d = doc.borrow_mut();
            d.wf.promote(sg, node, widget, &ty, seed)
        };
        match res {
            Ok(name) => {
                self.append_log(&format!("[subgraph] shown input \"{name}\""));
                self.edited(doc);
            }
            Err(e) => self.append_log(&format!("[subgraph] {e}")),
        }
    }

    /// Take a promoted input back off the node (frontend "Hide input").
    fn demote_input(&self, doc: &DocRef, sg: &str, name: &str) {
        let done = {
            let mut d = doc.borrow_mut();
            let at = d.wf.subgraphs.get(sg).and_then(|s| s.inputs.iter().position(|i| i.name == name));
            at.is_some_and(|at| d.wf.remove_input(sg, at))
        };
        if done {
            self.append_log(&format!("[subgraph] hid input \"{name}\""));
            self.edited(doc);
        }
    }

    /// Show every promotable inner widget of the subgraph instance `host` (the panel's
    /// HIDDEN list: not promoted, legacy proxy or modern, and not wired inside).
    fn show_all_inputs(&self, doc: &DocRef, host: &str) {
        let (ty, seeds): (String, Vec<(String, String, Value)>) = {
            let d = doc.borrow();
            let Some(node) = graph_ref(&d).nodes.iter().find(|n| n.id == host) else { return };
            let reg = self.registry.borrow();
            let seeds = graph_view::subgraph_advanced_widgets(&d.wf, node, &reg)
                .into_iter()
                .filter_map(|w| {
                    let (inner, name) = graph_view::interior_slot(&d.wf, &node.ty, &w.key, &reg)?;
                    Some((inner, name, w.value))
                })
                .collect();
            (node.ty.clone(), seeds)
        };
        for (node, widget, seed) in seeds {
            if self.append_proxy(doc, host, &node, &widget) {
                continue;
            }
            let socket = self.promote_ty(doc, &ty, &node, &widget, &seed);
            if let Err(e) = doc.borrow_mut().wf.promote(&ty, &node, &widget, &socket, seed) {
                self.append_log(&format!("[subgraph] {e}"));
            }
        }
        self.edited(doc);
    }

    /// On an instance still listing its promotions in legacy `properties.proxyWidgets`,
    /// promote by appending there. 1.60 turns that list into subgraph inputs on load, in
    /// list order after the existing ones, so a new real input would jump ahead of the
    /// proxies; the appended entry lands last, as in the web. False: no legacy list.
    fn append_proxy(&self, doc: &DocRef, host: &str, inner: &str, widget: &str) -> bool {
        let mut d = doc.borrow_mut();
        let Some(n) = graph_mut(&mut d).nodes.iter_mut().find(|n| n.id == host) else { return false };
        let Some(list) = n.properties.get_mut("proxyWidgets").and_then(Value::as_array_mut) else { return false };
        // `$$` entries are preview exposures: they don't make the instance a legacy one.
        if !list.iter().any(|p| p[1].as_str().is_some_and(|w| !w.starts_with("$$"))) {
            return false;
        }
        if !list.iter().any(|p| p[0].as_str() == Some(inner) && p[1].as_str() == Some(widget)) {
            list.push(serde_json::json!([inner, widget]));
        }
        true
    }

    /// Drop a legacy `properties.proxyWidgets` entry of the instance `host`.
    fn demote_proxy(&self, doc: &DocRef, host: &str, inner: &str, widget: &str) {
        {
            let mut d = doc.borrow_mut();
            let Some(n) = graph_mut(&mut d).nodes.iter_mut().find(|n| n.id == host) else { return };
            if let Some(list) = n.properties.get_mut("proxyWidgets").and_then(Value::as_array_mut) {
                list.retain(|p| !(p[0].as_str() == Some(inner) && p[1].as_str() == Some(widget)));
            }
        }
        self.edited(doc);
    }

    /// Socket type for a widget being promoted: the registry's declaration when it has one,
    /// else the shape of the current value (saved graphs omit widget sockets).
    fn promote_ty(&self, doc: &DocRef, sg: &str, node: &str, widget: &str, seed: &Value) -> String {
        let (inner_ty, declared) = {
            let d = doc.borrow();
            let Some(inner) = d.wf.subgraphs.get(sg).and_then(|s| s.graph.node(node)) else { return String::new() };
            let reg = self.registry.borrow();
            let declared = reg
                .get(&inner.ty)
                .and_then(|def| def.inputs.iter().find(|i| i.name == widget))
                .map(|i| i.type_name().to_owned());
            (inner.ty.clone(), declared)
        };
        let _ = inner_ty;
        declared.unwrap_or_else(|| match seed {
            Value::Bool(_) => "BOOLEAN".into(),
            Value::String(_) => "STRING".into(),
            Value::Number(n) if n.is_i64() || n.is_u64() => "INT".into(),
            Value::Number(_) => "FLOAT".into(),
            _ => "STRING".into(),
        })
    }

    /// Take every promoted input off the subgraph instance `host`.
    fn hide_all_inputs(&self, doc: &DocRef, host: &str) {
        let (ty, names): (String, Vec<String>) = {
            let d = doc.borrow();
            let Some(node) = graph_ref(&d).nodes.iter().find(|n| n.id == host) else { return };
            (node.ty.clone(), node.inputs.iter().filter(|i| i.widget.is_some()).map(|i| i.name.clone()).collect())
        };
        {
            let mut d = doc.borrow_mut();
            // Legacy proxies too; `$$` entries are preview exposures, not widgets.
            if let Some(n) = graph_mut(&mut d).nodes.iter_mut().find(|n| n.id == host) {
                if let Some(list) = n.properties.get_mut("proxyWidgets").and_then(Value::as_array_mut) {
                    list.retain(|p| p[1].as_str().is_some_and(|w| w.starts_with("$$")));
                }
            }
            for name in names {
                let at = d.wf.subgraphs.get(&ty).and_then(|s| s.inputs.iter().position(|i| i.name == name));
                if let Some(at) = at {
                    d.wf.remove_input(&ty, at);
                }
            }
        }
        self.edited(doc);
    }

    fn delete_group(&self, doc: &DocRef, gi: usize) {
        doc.borrow().canvas.select_group(None);
        {
            let mut d = doc.borrow_mut();
            let g = graph_mut(&mut d);
            if gi < g.groups.len() {
                g.groups.remove(gi);
            }
        }
        self.edited(doc);
    }

    fn fit_rect(&self, canvas: &canvas::Canvas, r: [f64; 4]) {
        let (w, h) = (canvas.area.width() as f64, canvas.area.height() as f64);
        if w < 10.0 || h < 10.0 || r[2] <= 0.0 || r[3] <= 0.0 {
            return;
        }
        let m = 40.0;
        let zoom = ((w - 2.0 * m) / r[2]).min((h - 2.0 * m) / r[3]).clamp(0.1, 1.0);
        canvas.set_view(zoom, (w / 2.0 - (r[0] + r[2] / 2.0) * zoom, h / 2.0 - (r[1] + r[3] / 2.0) * zoom));
    }

    fn fit_group(&self, doc: &DocRef, gi: usize) {
        let (canvas, rect) = {
            let d = doc.borrow();
            (d.canvas.clone(), graph_ref(&d).groups.get(gi).map(|g| g.bounding))
        };
        if let Some(r) = rect {
            self.fit_rect(&canvas, r);
        }
    }

    fn select_all(&self, doc: &DocRef) {
        let ids: Vec<String> = {
            let d = doc.borrow();
            graph_ref(&d).nodes.iter().map(|n| n.id.clone()).collect()
        };
        doc.borrow().canvas.select(&ids);
        self.append_log(&format!("selected {} nodes", ids.len()));
    }

    /// Create a node from `/object_info` defaults at a canvas position.
    fn create_node(&self, doc: &DocRef, name: &str, pos: (f64, f64)) -> Option<String> {
        if name.starts_with(registry::BLUEPRINT_PREFIX) {
            return self.insert_blueprint(doc, name, pos);
        }
        let Some(def) = self.registry.borrow().get(name).cloned() else {
            self.append_log(&format!("unknown node type {name}"));
            return None;
        };
        let id = {
            let mut d = doc.borrow_mut();
            let g = graph_mut(&mut d);
            let id = g.next_id();
            g.nodes.push(workflow::Node::from_def(&def, id.clone(), pos));
            id
        };
        self.refresh_doc(doc);
        doc.borrow().canvas.select(&[id.clone()]);
        self.set_dirty(doc, true);
        self.append_log(&format!("added {} at ({:.0}, {:.0})", def.display_name, pos.0, pos.1));
        Some(id)
    }

    /// Connect the node just created by the wire-drop picker to the socket the wire came
    /// from. The dragged type decides which of the new node's sockets is the partner.
    fn connect_new(&self, doc: &DocRef, new_id: &str, req: &(String, usize, bool, String)) {
        let (src, slot, out, ty) = req;
        let (from, from_slot, to, to_slot) = {
            let d = doc.borrow();
            let g = graph_ref(&d);
            let Some(new) = g.nodes.iter().find(|n| n.id == new_id) else { return };
            if *out {
                let Some((i, _)) = new.inputs.iter().enumerate().find(|(_, inp)| canvas::compatible(ty, &inp.ty)) else { return };
                (src.clone(), *slot, new_id.to_owned(), i)
            } else {
                let Some((i, _)) = new.outputs.iter().enumerate().find(|(_, o)| canvas::compatible(&o.ty, ty)) else { return };
                (new_id.to_owned(), i, src.clone(), *slot)
            }
        };
        doc.borrow().canvas.connect_ids(&from, from_slot, &to, to_slot);
        self.sync_doc(doc);
        self.edited(doc);
    }

    /// Run a widget-row menu action (see `canvas::widgets::menu`).
    fn widget_row_action(&self, doc: &DocRef, id: &str, row: usize, action: canvas::widgets::Action) {
        let Some((_, key, value)) = doc.borrow().canvas.widget_at_id(id, row) else { return };
        let mut d = doc.borrow_mut();
        let path = d.path.clone();
        let ok = match action {
            canvas::widgets::Action::Toggle => {
                let mut v = value;
                if let Some(o) = v.as_object_mut() {
                    let on = o.get("on").and_then(Value::as_bool).unwrap_or(true);
                    o.insert("on".to_owned(), Value::Bool(!on));
                }
                graph_view::apply_widget(&mut d.wf, &path, id, &key, v, "")
            }
            canvas::widgets::Action::MoveUp | canvas::widgets::Action::MoveDown => {
                let i = key.strip_prefix("lora:").and_then(|i| i.parse::<usize>().ok()).unwrap_or(0);
                let j = if action == canvas::widgets::Action::MoveUp { i.saturating_sub(1) } else { i + 1 };
                graph_view::swap_widget_rows(&mut d.wf, &path, id, i, j)
            }
            canvas::widgets::Action::Remove => graph_view::apply_widget(&mut d.wf, &path, id, &key, Value::Null, ""),
        };
        drop(d);
        if ok {
            self.render_doc(doc);
            self.set_dirty(doc, true);
        }
    }

    /// Context menu for whatever the right click landed on.
    /// Node actions, shared by the canvas context menu and the floating selection toolbox.
    /// Floating toolbox above the selected node(s) — `reference/Node Selection/`. It only offers
    /// what this engine can actually do (delete, colour, frame into a group, bypass, the node
    /// menu); it follows the selection every frame so panning and zooming keep it attached.
    fn selection_toolbar(&self, doc: &DocRef) -> gtk::Widget {
        let canvas = doc.borrow().canvas.clone();
        let bar = gtk::Box::new(gtk::Orientation::Horizontal, 0);
        bar.add_css_class("osd");
        bar.add_css_class("selection-toolbar");
        bar.set_halign(gtk::Align::Start);
        bar.set_valign(gtk::Align::Start);
        bar.set_visible(false);

        let icon = |name: &str, tip: &str| {
            gtk::Button::builder().icon_name(name).tooltip_text(tip).css_classes(["flat"]).build()
        };

        {
            let (me, d) = (self.clone(), doc.clone());
            let b = icon("cg-user-trash-symbolic", "Delete Selected Items");
            b.connect_clicked(move |_| {
                let ids = d.borrow().canvas.selected();
                me.delete_nodes(&d, &ids);
            });
            bar.append(&b);
        }

        // Colour: the chip shows the selection's colour, the popover the palette.
        let chip = gtk::DrawingArea::new();
        chip.set_content_width(16);
        chip.set_content_height(16);
        let shown = Rc::new(Cell::new(u32::MAX));
        {
            let shown = shown.clone();
            chip.set_draw_func(move |_, cr, w, h| {
                let c = shown.get();
                let (cx, cy, r) = (w as f64 / 2.0, h as f64 / 2.0, (w.min(h) as f64 / 2.0) - 1.5);
                cr.arc(cx, cy, r, 0.0, std::f64::consts::TAU);
                match c {
                    u32::MAX => {
                        // No colour on the selection: an empty ring, so the button still reads.
                        cr.set_source_rgba(1.0, 1.0, 1.0, 0.45);
                        cr.set_line_width(1.4);
                        let _ = cr.stroke();
                    }
                    c => {
                        cr.set_source_rgb(((c >> 16) & 0xff) as f64 / 255.0, ((c >> 8) & 0xff) as f64 / 255.0, (c & 0xff) as f64 / 255.0);
                        let _ = cr.fill();
                    }
                }
            });
        }
        let pick = gtk::MenuButton::new();
        pick.set_child(Some(&chip));
        pick.set_tooltip_text(Some("Node Colour"));
        pick.add_css_class("flat");
        let pop = gtk::Popover::new();
        pop.set_has_arrow(false);
        let palette = gtk::Box::new(gtk::Orientation::Vertical, 2);
        palette.set_margin_top(6);
        palette.set_margin_bottom(6);
        palette.set_margin_start(6);
        palette.set_margin_end(6);
        {
            let dot = |c: u32| {
                let a = gtk::DrawingArea::new();
                a.set_content_width(18);
                a.set_content_height(18);
                a.set_draw_func(move |_, cr, w, h| {
                    cr.set_source_rgb(((c >> 16) & 0xff) as f64 / 255.0, ((c >> 8) & 0xff) as f64 / 255.0, (c & 0xff) as f64 / 255.0);
                    cr.arc(w as f64 / 2.0, h as f64 / 2.0, (w.min(h) as f64 / 2.0) - 1.0, 0.0, std::f64::consts::TAU);
                    let _ = cr.fill();
                });
                a
            };
            let mut row: Option<gtk::Box> = None;
            for (i, (name, _, bg, _)) in NODE_COLORS.iter().enumerate() {
                if i % 4 == 0 {
                    let r = gtk::Box::new(gtk::Orientation::Horizontal, 2);
                    palette.append(&r);
                    row = Some(r);
                }
                let b = gtk::Button::builder().css_classes(["flat"]).tooltip_text(*name).build();
                b.set_child(Some(&dot(node_swatch(bg))));
                let (me, d, pop2) = (self.clone(), doc.clone(), pop.clone());
                b.connect_clicked(move |_| {
                    let ids = d.borrow().canvas.selected();
                    me.set_node_color(&d, &ids, Some(i));
                    pop2.popdown();
                });
                if let Some(r) = &row {
                    r.append(&b);
                }
            }
        }
        {
            let (me, d, pop2) = (self.clone(), doc.clone(), pop.clone());
            let none = gtk::Button::builder().label("No Color").css_classes(["flat"]).build();
            none.connect_clicked(move |_| {
                let ids = d.borrow().canvas.selected();
                me.set_node_color(&d, &ids, None);
                pop2.popdown();
            });
            palette.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
            palette.append(&none);
        }
        pop.set_child(Some(&palette));
        pick.set_popover(Some(&pop));
        bar.append(&pick);

        // Framing many nodes is a group in this engine (it has no "frame" node), so it only shows
        // up for multi-selections — same visibility rule as ComfyUI's arrange/frame buttons.
        let frame = icon("cg-zoom-fit-best-symbolic", "Frame Selected Nodes");
        {
            let (me, d) = (self.clone(), doc.clone());
            frame.connect_clicked(move |_| {
                let ids = d.borrow().canvas.selected();
                me.add_group(&d, &ids, None);
            });
        }
        frame.set_visible(false);
        bar.append(&frame);

        {
            let (me, d) = (self.clone(), doc.clone());
            let b = icon("cg-go-next-symbolic", "Bypass/Unbypass Selected Nodes");
            b.connect_clicked(move |_| {
                let ids = d.borrow().canvas.selected();
                me.bypass(&d, &ids);
            });
            bar.append(&b);
        }

        {
            let b = icon("cg-view-more-symbolic", "More Options");
            let (me, d, b2) = (self.clone(), doc.clone(), b.clone());
            b.connect_clicked(move |_| {
                let ids = d.borrow().canvas.selected();
                let Some(first) = ids.first().cloned() else { return };
                let entries = me.node_entries(&d, &first, &ids);
                let (w, h) = (b2.width() as f64, b2.height() as f64);
                me.show_menu(&b2, w / 2.0, h, entries);
            });
            bar.append(&b);
        }

        let keep = gtk::Button::builder().icon_name("cg-document-save-symbolic").tooltip_text("Add Subgraph to Library").css_classes(["flat"]).visible(false).build();
        {
            let (me, d) = (self.clone(), doc.clone());
            keep.connect_clicked(move |_| {
                let sel = d.borrow().canvas.selected();
                if let [id] = &sel[..] {
                    me.publish_subgraph(&d, id);
                }
            });
        }
        bar.append(&keep);

        // Follow the selection every frame. The tick lives on the canvas (always mapped) — a
        // hidden widget gets no frames, so the bar itself cannot own the callback.
        {
            let (cv, bar2, chip2, frame2) = (canvas.clone(), bar.clone(), chip.clone(), frame.clone());
            let (me, weak) = (self.clone(), Rc::downgrade(doc));
            canvas.follow(move || {
                let Some((x, y, w, _, count)) = cv.selection_box() else {
                    if bar2.is_visible() {
                        bar2.set_visible(false);
                    }
                    return;
                };
                let c = cv.selection_color().unwrap_or(u32::MAX);
                if c != shown.get() {
                    shown.set(c);
                    chip2.queue_draw();
                }
                if frame2.is_visible() != (count > 1) {
                    frame2.set_visible(count > 1);
                }
                let sub = count == 1 && weak.upgrade().is_some_and(|d| cv.selected().first().is_some_and(|id| me.is_subgraph(&d, id)));
                if keep.is_visible() != sub {
                    keep.set_visible(sub);
                }
                let cx = x + w / 2.0;
                let (mx, my) = (
                    (cx - bar2.width() as f64 / 2.0).round().max(4.0) as i32,
                    (y - 16.0 - bar2.height() as f64).round().max(4.0) as i32,
                );
                if bar2.margin_start() != mx {
                    bar2.set_margin_start(mx);
                }
                if bar2.margin_top() != my {
                    bar2.set_margin_top(my);
                }
                if !bar2.is_visible() {
                    bar2.set_visible(true);
                }
            });
        }
        bar.upcast()
    }

    fn text_dialog(&self, title: &str, initial: &str, on_ok: impl Fn(String) + 'static) {
        let Some(win) = self.root.root().and_downcast::<gtk::Window>() else { return };
        let dlg = gtk::Window::builder()
            .title(title)
            .transient_for(&win)
            .modal(true)
            .default_width(380)
            .build();
        let hb = gtk::HeaderBar::new();
        dlg.set_titlebar(Some(&hb));
        let entry = gtk::Entry::builder().text(initial).activates_default(true).build();
        let cancel = gtk::Button::with_label("Cancel");
        let ok = gtk::Button::with_label("OK");
        ok.add_css_class("suggested-action");
        let row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row.set_halign(gtk::Align::End);
        row.append(&cancel);
        row.append(&ok);
        let bx = gtk::Box::new(gtk::Orientation::Vertical, 12);
        bx.append(&entry);
        bx.append(&row);
        bx.set_margin_top(18);
        bx.set_margin_bottom(18);
        bx.set_margin_start(18);
        bx.set_margin_end(18);
        dlg.set_child(Some(&bx));
        dlg.set_default_widget(Some(&ok));
        let d = dlg.clone();
        cancel.connect_clicked(move |_| d.close());
        let d = dlg.clone();
        let on_ok = Rc::new(on_ok);
        ok.connect_clicked(move |_| {
            on_ok(entry.text().to_string());
            d.close();
        });
        dlg.present();
    }

    /// Stop a backend we launched (Drop kills its process group). Call on window close:
    /// child widgets never get "destroy" in GTK4, and PDEATHSIG alone can't make a script
    /// blocked on a foreground command run its cleanup trap.
    pub fn stop_backend(&self) {
        if let Some(b) = self.proc.borrow_mut().take() {
            self.append_log("[backend] shutting down the launch we started…");
            b.stop_hard();
        }
    }

    /// LoRA Manager (comfyui-lora-manager) is a full web app the backend serves at
    /// `/loras`; it has no native equivalent. Rather than link WebKit (the host has
    /// no webkitgtk-6.0 headers to build against), hand it to the host browser in
    /// app mode — no tabs, no URL bar, the page fills a rounded CSD window, which is
    /// exactly the "GNOME window with the UI filling it" look.
    /// Close the utility dialogs (Settings, Templates). Called when the app is activated again.
    pub fn hide_dialogs(&self) {
        crate::workspace::settings::close_open();
    }

    fn open_settings(&self) {
        // Second click / Ctrl+, closes it again, so the window can always be dismissed.
        if settings::close_open() {
            return;
        }
        settings::open(self);
    }

    /// LoRA Manager is a web app (see [crate::lora_view]): the backend serves it at `/loras`.
    fn open_lora_manager(&self) {
        let Some(client) = self.client.borrow().clone() else {
            self.append_log("[lora] not connected");
            return;
        };
        let url = format!("{}/loras", client.base_url());
        crate::lora_view::open(self.root.root().and_downcast::<gtk::Window>().as_ref(), &url);
        self.append_log(&format!("[lora] {url} → in-app viewer"));
    }

    pub fn append_log(&self, line: &str) {
        let buf = self.log.buffer();
        let from = buf.end_iter().offset();
        let text = strip_ansi(line.trim_end_matches('\n'));
        buf.insert(&mut buf.end_iter(), &text);
        let tag = if text.contains("ERROR") || text.contains("rror:") || text.contains("Traceback") {
            Some(("log-err", "#e5484d"))
        } else if text.contains("WARNING") || text.contains("lost connection") {
            Some(("log-warn", "#d9a000"))
        } else {
            None
        };
        if let Some((name, colour)) = tag {
            let table = buf.tag_table();
            if table.lookup(name).is_none() {
                buf.create_tag(Some(name), &[("foreground", &colour)]);
            }
            buf.apply_tag_by_name(name, &buf.iter_at_offset(from), &buf.end_iter());
        }
        buf.insert(&mut buf.end_iter(), "\n");
        let extra = buf.line_count() - MAX_LOG_LINES;
        if extra > 0 {
            let mut start = buf.start_iter();
            let mut cut = buf.iter_at_line(extra).unwrap_or(buf.start_iter());
            buf.delete(&mut start, &mut cut);
        }
        let mark = buf.create_mark(None, &buf.end_iter(), false);
        self.log.scroll_mark_onscreen(&mark);
        buf.delete_mark(&mark);
    }

    pub fn start(&self, cfg: backend::LaunchConfig) {
        // The MTB panel browses `<comfy_dir>/input` and `<comfy_dir>/output`; the "Skip" button
        // launches with an empty config, so fall back to the saved folder from launch.ini.
        let dir = cfg.comfy_dir.clone().or_else(|| backend::LaunchConfig::load().comfy_dir);
        if dir.is_some() || self.root_dir.borrow().is_none() {
            *self.root_dir.borrow_mut() = dir;
        }
        if let Some(m) = self.media.borrow().clone() {
            m.reload();
        }
        *self.launch.borrow_mut() = Some(cfg.clone());
        self.spawn_backend(&cfg);
        self.append_log(&format!("Connecting to {} …", cfg.base_url()));
        self.title.set_subtitle(&format!("Connecting to {}…", cfg.base_url()));
        self.poll_backend(cfg, 0);
    }

    fn spawn_backend(&self, cfg: &backend::LaunchConfig) -> bool {
        let Some(what) = cfg.script.as_ref().or(cfg.comfy_dir.as_ref()) else { return false };
        self.append_log(&format!("$ {} {}", what.display(), cfg.args));
        let me = self.clone();
        match backend::spawn(cfg, move |l| me.append_log(l)) {
            Ok(p) => *self.proc.borrow_mut() = Some(p),
            Err(e) => self.append_log(&format!("[launch failed] {e}")),
        }
        true
    }

    /// Relaunch the backend we started, keeping the UI (tabs, unsaved edits) open. The ws thread
    /// reconnects by itself and reloads node definitions; only a never-connected UI needs polling.
    /// Returns false when this UI launched nothing (attached to a foreign backend).
    pub fn restart_backend(&self) -> bool {
        let Some(cfg) = self.launch.borrow().clone() else { return false };
        if cfg.script.is_none() && cfg.comfy_dir.is_none() {
            return false;
        }
        self.append_log("[backend] restarting…");
        self.stop_backend();
        self.spawn_backend(&cfg);
        if self.client.borrow().is_none() {
            self.poll_backend(cfg, 0);
        }
        true
    }

    /// Probe until the backend answers (a freshly launched ComfyUI takes a while).
    fn poll_backend(&self, cfg: backend::LaunchConfig, attempt: u32) {
        let me = self.clone();
        glib::spawn_future_local(async move {
            let (h, p) = (cfg.host.clone(), cfg.port);
            let res = gio::spawn_blocking(move || backend::probe(&h, p)).await.unwrap_or_else(|_| Err("probe panicked".into()));
            match res {
                Ok(status) => {
                    me.append_log(&format!("Connected: {status}"));
                    me.title.set_subtitle(&format!("Connected · {}", cfg.base_url()));
                    // Port already served by something else: our launch lost the bind race.
                    // Saying so out loud explains "why does my old queue show up".
                    if me.proc.borrow().as_ref().is_some_and(|b| !b.is_running()) {
                        me.append_log(&format!(
                            "[backend] the process we launched exited at once — {} is served by an already-running backend",
                            cfg.base_url()
                        ));
                    }
                    me.on_connected(api::Client::new(&cfg.host, cfg.port));
                }
                Err(e) => {
                    if attempt % 5 == 0 { me.append_log(&format!("Backend not reachable yet: {e}")); }
                    me.title.set_subtitle(&format!("Waiting for {}…", cfg.base_url()));
                    glib::timeout_future(Duration::from_secs(2)).await;
                    me.poll_backend(cfg, attempt + 1);
                }
            }
        });
    }
}

impl Workspace {
    /// Backend is up: load node definitions and start the event stream.
    fn on_connected(&self, client: api::Client) {
        *self.client.borrow_mut() = Some(client.clone());
        self.online.set(true);
        self.load_snap_settings(client.clone());
        self.load_history();
        self.load_registry();
        self.refresh_workflows();
        install_model_previews(client.clone());
        let c = client.clone();
        let me = self.clone();
        glib::spawn_future_local(async move {
            let base = c.base_url().to_owned();
            if let Ok(cat) = gtk::gio::spawn_blocking(move || crate::settings_defs::catalog(&c)).await {
                crate::implant::start(&base, &cat.core_refs);
                let m = me.clone();
                crate::implant::on_change(move |key, delta| m.on_hooks(key, delta));
                let m2 = me.clone();
                crate::implant::on_dom(move || {
                    if let Some(doc) = m2.active_doc() {
                        m2.sync_doc(&doc); // keep unsaved moves, then rebuild the rows
                        m2.render_doc(&doc);
                    }
                });
                if let Some(doc) = me.active_doc() {
                    me.mirror(&doc); // loaded once the extensions are
                }
                if let Some(r) = crate::implant::ready().await {
                    me.install_extension_commands(&r);
                }
            }
        });

        let (tx, rx) = async_channel::unbounded();
        client.spawn_ws(tx);
        let me = self.clone();
        glib::spawn_future_local(async move {
            while let Ok(ev) = rx.recv().await {
                me.on_ws_event(ev);
            }
        });
    }

    /// Snap settings for every canvas, present and future.
    fn set_snap(&self, always: bool, grid: f64) {
        *self.snap.borrow_mut() = (always, grid);
        for d in self.docs.borrow().iter() {
            d.borrow().canvas.set_snap(always, grid);
        }
    }

    /// `Comfy.LinkRenderMode` for every canvas, present and future.
    /// Rows changed shape (a setting that adds or drops canvas rows): rebuild every tab.
    pub fn refresh_rows(&self) {
        self.redraw_all();
    }

    pub fn redraw_canvases(&self) {
        for d in self.docs.borrow().iter() {
            canvas::repaint(&d.borrow().canvas.area);
        }
    }

    /// Extension commands: listed in the canvas menu, keybindings become window shortcuts.
    fn install_extension_commands(&self, r: &crate::implant::Ready) {
        let side = r.sidebars.iter().filter_map(|c| Some((format!("panel:{}", c["id"].as_str()?), c["title"].as_str()?.to_owned())));
        menus::set_extension_commands(r.commands.iter().filter_map(|c| Some((c["id"].as_str()?.to_owned(), c["label"].as_str()?.to_owned()))).chain(side).collect());
        let keys = gtk::ShortcutController::new();
        for k in &r.keybindings {
            let (Some(id), Some(key)) = (k["id"].as_str(), k["key"].as_str()) else { continue };
            let flag = |n: &str, m: &'static str| if k[n].as_bool() == Some(true) { m } else { "" };
            let combo = format!("{}{}{}{}", flag("ctrl", "<Control>"), flag("alt", "<Alt>"), flag("shift", "<Shift>"), if key.chars().count() == 1 { key.to_lowercase() } else { key.to_owned() });
            let Some(trigger) = gtk::ShortcutTrigger::parse_string(&combo) else { continue };
            let (id, me) = (id.to_owned(), self.clone());
            keys.add_shortcut(gtk::Shortcut::new(
                Some(trigger),
                Some(gtk::CallbackAction::new(move |_, _| {
                    if me.typing() {
                        return glib::Propagation::Proceed;
                    }
                    crate::implant::run_command(&id);
                    glib::Propagation::Stop
                })),
            ));
        }
        self.root.add_controller(keys);
    }

    /// Alt+Shift+M / canvas menu: toggle the minimap and persist `Comfy.Minimap.Visible`.
    pub fn toggle_minimap(&self) {
        let on = !canvas::minimap_on();
        set_minimap(on);
        self.redraw_canvases();
        if let Some(c) = self.client.borrow().clone() {
            glib::spawn_future_local(async move {
                let _ = gio::spawn_blocking(move || c.set_setting("Comfy.Minimap.Visible", Value::from(on))).await;
            });
        }
    }

    /// Persist `Comfy.LinkRenderMode` (server-wide) and apply it.
    fn save_link_mode(&self, mode: i32) {
        self.set_link_mode(mode);
        if let Some(c) = self.client.borrow().clone() {
            glib::spawn_future_local(async move {
                let _ = gio::spawn_blocking(move || c.set_setting("Comfy.LinkRenderMode", Value::from(mode))).await;
            });
        }
    }

    fn link_button_clicked(&self, b: &gtk::Button) {
        let cur = self.link_mode.get();
        if settings::link_behaviour() == "toggle" {
            let last = self.last_link.get();
            if cur == -1 {
                self.save_link_mode(last);
            } else {
                self.last_link.set(cur);
                self.save_link_mode(-1);
            }
            return;
        }
        let pop = gtk::Popover::new();
        let col = gtk::Box::new(gtk::Orientation::Vertical, 0);
        for (m, name) in [(0, "Straight"), (1, "Linear"), (2, "Spline"), (-1, "Hidden")] {
            let r = gtk::ToggleButton::builder().label(name).css_classes(["flat"]).active(cur == m).build();
            let (me, p) = (self.clone(), pop.clone());
            r.connect_clicked(move |_| {
                me.save_link_mode(m);
                p.popdown();
            });
            col.append(&r);
        }
        pop.set_child(Some(&col));
        pop.set_parent(b);
        pop.connect_closed(|p| p.unparent());
        pop.popup();
    }

    fn set_link_mode(&self, mode: i32) {
        self.link_mode.set(mode);
        for d in self.docs.borrow().iter() {
            d.borrow().canvas.set_link_mode(mode);
        }
    }

    /// `Comfy.Execution.PreviewMethod` (live preview frames during sampling).
    pub fn set_preview_method(&self, method: &str) {
        *self.preview_method.borrow_mut() = method.to_owned();
    }

    /// `Comfy.SnapToGrid.GridSize` + `pysssss.SnapToGrid` decide whether dragging snaps.
    fn load_snap_settings(&self, c: api::Client) {
        let me = self.clone();
        glib::spawn_future_local(async move {
            let v = match gio::spawn_blocking(move || c.settings()).await {
                Ok(Ok(m)) => Value::Object(m.into_iter().collect()),
                Ok(Err(e)) => {
                    me.append_log(&format!("[settings] {e}"));
                    Value::Null
                }
                Err(_) => Value::Null,
            };
            let grid = v.get("Comfy.SnapToGrid.GridSize").and_then(Value::as_f64).unwrap_or(0.0);
            let always = v.get("pysssss.SnapToGrid").and_then(Value::as_bool).unwrap_or(false);
            me.set_snap(always, grid);
            // Litegraph's enum: -1 hidden, 0 straight, 1 linear, 2 spline (the default).
            me.set_link_mode(v.get("Comfy.LinkRenderMode").and_then(Value::as_i64).map_or(2, |m| m as i32));
            for k in [settings::LINK_BTN, settings::LINK_SHOW, settings::RESIZE_SIDE, settings::RESIZE_GRIP, settings::SLOT_HOVER, settings::BATCH_STEP, settings::LORA_ROWS, settings::SIZE_COPY, settings::FIND_IN_TEXT, settings::SUGGEST_ENTER, settings::SUGGEST_TAP, settings::IMAGE_DRAG, settings::TOGGLE_CIRCLE, settings::SHIFT_IND, settings::BATCH_N, settings::BATCH_BTN, settings::QUEUE_TABS, settings::QUEUE_ORDER, settings::QUEUE_COUNT, settings::QUEUE_RELOAD] {
                settings::apply_gnome(k, v.get(k).unwrap_or(&Value::Null));
            }
            me.apply_queue_ui();
            me.d2.set_enabled(v.get("D2.ProgressPreview.Visible").and_then(Value::as_bool).unwrap_or(true));
            graph_view::KEEP_ALL_LINKS.store(v.get("Comfy.Node.BypassAllLinksOnDelete").and_then(Value::as_bool).unwrap_or(true), std::sync::atomic::Ordering::Relaxed);
            set_minimap(v.get("Comfy.Minimap.Visible").and_then(Value::as_bool).unwrap_or(true));
            *me.preview_method.borrow_mut() = v
                .get("Comfy.Execution.PreviewMethod")
                .and_then(Value::as_str)
                .unwrap_or("default")
                .to_owned();
            crate::canvas::widgets::set_inline_text(v.get(settings::TEXT_EDITOR).and_then(Value::as_str) == Some("inline"));
            settings::set_caption_above(v.get(settings::CAPTION).and_then(Value::as_str) == Some("above"));
            me.set_side_themed(v.get(settings::SIDE_THEME).and_then(Value::as_bool).unwrap_or(false));
            (me.pin_toggle)(v.get(settings::PIN_TOGGLE).and_then(Value::as_bool).unwrap_or(false));
            crate::theme::set_server_palettes(v.get("Comfy.CustomColorPalettes"));
            settings::apply_theme(|k| v.get(k).cloned());
            me.redraw_canvases();
            me.persist.set(v.get("Comfy.Workflow.Persist").and_then(Value::as_bool).unwrap_or(true));
            me.restore_session();
            if me.docs.borrow().is_empty() {
                me.doc_or_blank("Untitled");
            }
        });
    }

    /// `GET /object_info` → node registry (again after a reconnect: the backend may have new nodes).
    /// Show the native D2 Progress Preview only when d2-nodes-comfyui is installed.
    fn detect_d2(&self) {
        let Some(c) = self.client.borrow().clone() else { return };
        let me = self.clone();
        glib::spawn_future_local(async move {
            if let Ok(Ok(v)) = gio::spawn_blocking(move || c.get("/extensions")).await {
                let on = v.as_array().is_some_and(|a| a.iter().any(|p| p.as_str().is_some_and(|p| p.ends_with("/D2_ProgressPreview.js"))));
                me.d2.set_installed(on);
            }
        });
    }

    fn load_registry(&self) {
        let Some(c) = self.client.borrow().clone() else { return };
        let me = self.clone();
        glib::spawn_future_local(async move {
            let t = std::time::Instant::now();
            // `/i18n` carries the custom-node display names the V3 schema omits
            // (`easy wildcards` -> "Wildcards"). It is small, so fetch it alongside.
            match gio::spawn_blocking(move || {
                let v = c.get("/object_info")?;
                let i18n = c.get("/i18n").unwrap_or(Value::Null);
                // Thousands of node types: parsed here, not on the UI thread.
                let mut reg = registry::Registry::from_object_info(&v);
                reg.apply_display_names(&i18n);
                Ok::<_, String>(reg)
            })
            .await
            {
                Ok(Ok(reg)) => {
                    me.append_log(&format!(
                        "Loaded {} node types in {} categories ({} ms)",
                        reg.nodes.len(),
                        reg.by_category().len(),
                        t.elapsed().as_millis()
                    ));
                    *me.registry.borrow_mut() = reg;
                    // Titles/widget labels come from /object_info.
                    me.redraw_all();
                    me.load_blueprints();
                }
                Ok(Err(e)) => me.append_log(&format!("[object_info] {e}")),
                Err(_) => me.append_log("[object_info] worker panicked"),
            }
        });
    }

    /// Outline the running node (subgraph inner ids "75:73" map to their host "75").
    fn set_running(&self, node: Option<&str>) {
        let doc = self.run_doc.borrow().as_ref().and_then(|w| w.upgrade());
        if let Some(d) = doc {
            let id = node.map(|n| n.split(':').next().unwrap_or(n).to_owned());
            d.borrow().canvas.set_running(id);
        }
    }

    /// Remember a root node's output images and show them on its canvas node.
    /// Text a node reported (Preview Any, ShowText|pysssss) goes into its read-only box.
    fn show_text(&self, node: Option<&str>, text: &[String]) {
        let doc = self.run_doc.borrow().as_ref().and_then(|w| w.upgrade());
        let (Some(d), Some(id)) = (doc, node.filter(|n| !n.contains(':'))) else { return };
        if text.is_empty() || !d.borrow().path.is_empty() {
            return;
        }
        {
            let mut doc = d.borrow_mut();
            let Some(n) = doc.wf.root.nodes.iter_mut().find(|n| n.id == id && matches!(n.ty.as_str(), "PreviewAny" | "ShowText|pysssss")) else { return };
            n.widgets_values = if n.ty == "PreviewAny" { serde_json::json!([text.join("\n")]) } else { serde_json::json!([text]) };
        }
        self.render_doc(&d);
    }

    fn show_outputs(&self, node: Option<&str>, images: &[api::OutputImage]) {
        let doc = self.run_doc.borrow().as_ref().and_then(|w| w.upgrade());
        let (Some(d), Some(id)) = (doc, node.filter(|n| !n.contains(':'))) else { return };
        let keys: Vec<String> = images.iter().map(api::OutputImage::query).collect();
        d.borrow_mut().outputs.insert(id.to_owned(), keys.clone());
        if d.borrow().path.is_empty() {
            d.borrow().canvas.set_node_images(id, keys);
            self.load_images(&d);
        }
    }

    fn on_ws_event(&self, ev: api::WsEvent) {
        use api::WsEvent::*;
        match ev {
            Js(raw) => crate::implant::ws(&raw),
            Connected => {
                let base = self.client.borrow().as_ref().map(|c| c.base_url().to_owned()).unwrap_or_default();
                self.title.set_subtitle(&format!("Connected · {base}"));
                if self.online.replace(true) {
                    self.append_log("[ws] connected");
                } else {
                    // Backend restarted: node packs / queue / workflows may all have changed.
                    self.append_log("[ws] reconnected — reloading node definitions");
                    self.load_registry();
                    self.load_history();
                    self.refresh_workflows();
                }
                self.refresh_queue();
                self.detect_d2();
            }
            // Log the drop once; the ws thread keeps retrying every 2 s silently.
            Disconnected(why) => {
                if self.online.replace(false) {
                    self.append_log(&format!("[ws] lost connection: {why} — reconnecting…"));
                    let base = self.client.borrow().as_ref().map(|c| c.base_url().to_owned()).unwrap_or_default();
                    self.title.set_subtitle(&format!("Disconnected · waiting for {base}…"));
                    self.progress.set_visible(false);
                    // Nothing can be running on a backend that is gone; the queue key reset
                    // makes the next snapshot after reconnect re-apply button state.
                    self.stop_btn.set_sensitive(false);
                    self.interrupt_btn.set_sensitive(false);
                    self.queue_key.borrow_mut().clear();
                    self.set_running(None);
                }
            }
            Status { queue_remaining } => {
                self.append_log(&format!("[ws] queue: {queue_remaining} remaining"));
                self.refresh_queue();
            }
            Progress { value, max, node } => {
                self.title.set_subtitle(&format!("Running node {} · {value}/{max}", node.unwrap_or_default()));
                let fraction = if max > 0 { (value as f64 / max as f64).clamp(0.0, 1.0) } else { 0.0 };
                self.progress.set_fraction(fraction);
                self.progress.set_visible(true);
            }
            Executing { node: None, prompt_id } => {
                self.progress.set_visible(false);
                self.set_running(None);
                self.append_log(&format!("[ws] prompt {} finished", prompt_id.clone().unwrap_or_default()));
                self.refresh_queue();
                self.note_finished(prompt_id);
            }
            Executing { node: Some(n), .. } => {
                self.progress.set_fraction(0.0);
                self.progress.set_visible(false);
                self.set_running(Some(&n));
                self.follow(&n);
                self.append_log(&format!("[ws] executing node {n}"));
                self.refresh_queue();
            }
            ExecutionStart { prompt_id } => {
                let (ram, swap) = self.mem.get();
                self.run_watch.replace(Some(RunWatch { t0: std::time::Instant::now(), swap0: swap, peak_ram: ram, peak_swap: swap }));
                self.progress.set_fraction(0.0);
                self.progress.set_visible(false);
                self.append_log(&format!("[ws] prompt {prompt_id} started"));
                self.refresh_queue();
            }
            ExecutionError { message, node } => {
                self.progress.set_visible(false);
                if let Some(d) = self.run_doc.borrow().as_ref().and_then(|w| w.upgrade()) {
                    let id = node.split(':').next().unwrap_or_default().to_owned();
                    d.borrow().canvas.set_errors(vec![(id, message.clone())]);
                }
                self.append_log(&format!("[ws] ERROR {message}"));
                self.refresh_queue();
            }
            Preview { bytes, display_node } => {
                // Live frames are transient (no filename to re-fetch) — enlarge nothing.
                self.preview_items.borrow_mut().clear();
                // Same rule as the web UI: the frame goes on the backend's display node
                // (the outer host for subgraphs/custom samplers), not the inner worker.
                self.live_frame(display_node, bytes);
            }
            Executed { node, images, text } => {
                self.show_text(node.as_deref(), &text);
                self.append_log(&format!("[ws] executed {}: {} images", node.clone().unwrap_or_default(), images.len()));
                self.show_outputs(node.as_deref(), &images);
                *self.preview_items.borrow_mut() =
                    images.iter().map(|i| (i.filename.clone(), i.query())).collect();
                if let Some(img) = images.into_iter().next().filter(|i| matches!(api::media_kind(&i.filename), api::Kind::Image | api::Kind::Anim)) {
                    let Some(client) = self.client.borrow().clone() else { return };
                    let me = self.clone();
                    let caption = format!("{}{}", img.subfolder, img.filename);
                    glib::spawn_future_local(async move {
                        let got = gio::spawn_blocking(move || {
                            let b = client.view_query(&img.query())?;
                            gtk::gdk::Texture::from_bytes(&glib::Bytes::from_owned(b)).map_err(|e| e.to_string())
                        });
                        match got.await {
                            Ok(Ok(tex)) => me.show_texture(&tex, &caption),
                            Ok(Err(e)) => me.append_log(&format!("[preview] {e}")),
                            Err(_) => me.append_log("[preview] worker panicked"),
                        }
                    });
                }
            }
            // DaSiWa monitor pushes ~1 msg/s: header readout, never the log.
            Other { kind, data } if kind == "dasiwa.system_monitor" => {
                self.update_monitor(&data);
            }
            Other { kind, data } if kind == "execution_success" => {
                if let Some(w) = self.run_watch.take() {
                    self.append_log(&w.report());
                }
                self.refresh_queue();
                self.d2_success(data["prompt_id"].as_str().unwrap_or_default());
            }
            Other { kind, .. } if kind.starts_with("execution_") || kind == "progress_state" => {
                self.refresh_queue();
            }
            Other { kind, data } => {
                let d = data.to_string();
                self.append_log(&format!("[ws] {kind} {}", &d[..d.floor_char_boundary(160)]))
            }
        }
    }
}

/// Is (x, y) of `w` on a button (or inside one)?
fn on_button(w: &gtk::Widget, x: f64, y: f64) -> bool {
    let mut hit = w.pick(x, y, gtk::PickFlags::DEFAULT);
    while let Some(h) = hit {
        if h.is::<gtk::Button>() {
            return true;
        }
        if &h == w {
            return false;
        }
        hit = h.parent();
    }
    false
}

/// `/view` with retries. While the backend swaps models (RAM full, disk busy) a request
/// can fail or time out; a preview that failed once used to stay blank for good.
/// JSON equality with numbers compared by value (an integer and the same float are equal).
fn same_json(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x == y || x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(p, q)| same_json(p, q)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, v)| y.get(k).is_some_and(|w| same_json(v, w))),
        _ => a == b,
    }
}

/// First differing JSON path between two snapshots (CG_UNDO_DEBUG).
fn undo_diff(a: &Value, b: &Value) -> String {
    fn walk(a: &Value, b: &Value, path: &mut String) -> bool {
        match (a, b) {
            (Value::Object(x), Value::Object(y)) => {
                for k in x.keys().chain(y.keys()) {
                    let n = path.len();
                    path.push_str(&format!(".{k}"));
                    if walk(x.get(k).unwrap_or(&Value::Null), y.get(k).unwrap_or(&Value::Null), path) { return true; }
                    path.truncate(n);
                }
                false
            }
            (Value::Array(x), Value::Array(y)) if x.len() == y.len() => {
                for (i, (p, q)) in x.iter().zip(y).enumerate() {
                    let n = path.len();
                    path.push_str(&format!("[{i}]"));
                    if walk(p, q, path) { return true; }
                    path.truncate(n);
                }
                false
            }
            _ => !same_json(a, b),
        }
    }
    let mut p = String::new();
    walk(a, b, &mut p);
    let get = |v: &Value| v.pointer(&p.replace('.', "/").replace('[', "/").replace(']', "")).map(|v| v.to_string().chars().take(120).collect::<String>()).unwrap_or_default();
    format!("{p}: {} -> {}", get(a), get(b))
}

fn view_retry(client: &api::Client, q: &str) -> Result<Vec<u8>, String> {
    let mut last = String::new();
    for wait in [0u64, 2, 4, 8] {
        std::thread::sleep(Duration::from_secs(wait));
        match client.view_query(q) {
            Ok(b) if !b.is_empty() => return Ok(b),
            Ok(_) => last = "empty response".into(),
            Err(e) => last = e,
        }
    }
    Err(last)
}

/// First frame of a backend video. ffmpeg reads the URL itself (it stops after one frame)
/// rather than us downloading the whole clip into memory first; a download is the fallback.
fn video_frame_view(client: &api::Client, q: &str) -> Result<Vec<u8>, String> {
    let url = format!("{}/view?{q}", client.base_url());
    if let Some(b) = video_frame_file(std::path::Path::new(&url)) {
        return Ok(b);
    }
    let b = view_retry(client, q)?;
    video_frame(&b).ok_or_else(|| "no ffmpeg / undecodable video".to_owned())
}

/// First frame of a video as PNG via the system `ffmpeg` (None when missing / not decodable).
fn video_frame(video: &[u8]) -> Option<Vec<u8>> {
    let tmp = std::env::temp_dir().join(format!("cg-frame-{}-{}.bin", std::process::id(), video.len()));
    std::fs::write(&tmp, video).ok()?;
    let out = video_frame_file(&tmp);
    std::fs::remove_file(&tmp).ok();
    out
}

/// First frame of a video file on disk as PNG (MTB tiles; no copy of the clip).
pub(super) fn video_frame_file(path: &std::path::Path) -> Option<Vec<u8>> {
    let out = std::process::Command::new("ffmpeg")
        .args(["-v", "error", "-i"])
        .arg(path)
        .args(["-frames:v", "1", "-f", "image2pipe", "-c:v", "png", "pipe:1"])
        .output();
    out.ok().filter(|o| o.status.success() && !o.stdout.is_empty()).map(|o| o.stdout)
}

/// Keep the lightbox's video cache to the newest 24 files.
fn prune_view_cache(dir: &std::path::Path) {
    let Ok(rd) = std::fs::read_dir(dir) else { return };
    let mut files: Vec<_> = rd.flatten().filter_map(|e| Some((e.metadata().ok()?.modified().ok()?, e.path()))).collect();
    if files.len() < 24 {
        return;
    }
    files.sort();
    for (_, p) in &files[..files.len() - 23] {
        std::fs::remove_file(p).ok();
    }
}

/// Bytes for a lightbox item: `file:<path>` is read from disk (media browser), anything else
/// is a `/view` query on the backend.
fn fetch_media(client: Option<&api::Client>, q: &str) -> Result<Vec<u8>, String> {
    match (q.strip_prefix("file:"), client) {
        (Some(p), _) => std::fs::read(p).map_err(|e| e.to_string()),
        (None, Some(c)) => c.view_query(q),
        (None, None) => Err("not connected".into()),
    }
}

// Mute / volume the video lightbox's own transport controls were last left at. Every
// `set_file` builds a fresh media stream, which would reset them, so they are re-applied.
thread_local!(static VID_AUDIO: Cell<(bool, f64)> = const { Cell::new((false, 1.0)) });

/// Apply the remembered mute / volume to `video`'s stream and record whatever the user picks.
fn sync_video_audio(video: &gtk::Video) {
    let Some(stream) = video.media_stream() else { return };
    let (muted, volume) = VID_AUDIO.with(Cell::get);
    stream.set_muted(muted);
    stream.set_volume(volume);
    stream.connect_muted_notify(|s| VID_AUDIO.with(|c| c.set((s.is_muted(), c.get().1))));
    stream.connect_volume_notify(|s| VID_AUDIO.with(|c| c.set((c.get().0, s.volume()))));
}

/// Play a multi-frame gif/webp/apng on `pic`; false when it is a still (or undecodable) and
/// the caller should show it as a plain texture. `gen` stops the loop once the lightbox moves on.
/// Decode `bytes` scaled to fit `px`×`px` — call from a worker thread. A thumbnail shown at
/// 44px must not decode (and upload to the GPU) a full-size render on the main thread: that
/// is what made scrolling the queue hitch.
pub(crate) fn thumb_texture(bytes: &[u8], px: i32) -> Option<gtk::gdk::Texture> {
    let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from(bytes));
    let pb = gtk::gdk::gdk_pixbuf::Pixbuf::from_stream_at_scale(&stream, px, px, true, gio::Cancellable::NONE).ok()?;
    #[allow(deprecated)]
    Some(gtk::gdk::Texture::for_pixbuf(&pb))
}

/// GIF / WebP may animate (`play_anim`); anything else can be decoded off the main thread.
fn maybe_animated(b: &[u8]) -> bool {
    b.starts_with(b"GIF8") || (b.starts_with(b"RIFF") && b.get(8..12) == Some(b"WEBP"))
}

fn play_anim(pic: &gtk::Picture, bytes: &[u8], gen: &Rc<std::cell::Cell<u32>>, n: u32) -> bool {
    use gtk::gdk::gdk_pixbuf::{prelude::*, PixbufAnimation};
    let stream = gio::MemoryInputStream::from_bytes(&glib::Bytes::from(bytes));
    let Ok(anim) = PixbufAnimation::from_stream(&stream, gio::Cancellable::NONE) else { return false };
    if anim.is_static_image() {
        return false;
    }
    fn tick(pic: gtk::Picture, iter: gtk::gdk::gdk_pixbuf::PixbufAnimationIter, gen: Rc<std::cell::Cell<u32>>, n: u32) {
        #[allow(deprecated)]
        pic.set_paintable(Some(&gtk::gdk::Texture::for_pixbuf(&iter.pixbuf())));
        let Some(d) = iter.delay_time() else { return };
        glib::timeout_add_local_once(d.max(std::time::Duration::from_millis(20)), move || {
            if gen.get() == n {
                iter.advance(std::time::SystemTime::now());
                tick(pic, iter, gen, n);
            }
        });
    }
    tick(pic.clone(), anim.iter(None), gen.clone(), n);
    true
}

/// "Today" / "Yesterday" / "7 Nov 2026" for an epoch-millisecond timestamp.
fn day_label(ms: i64) -> String {
    let Ok(dt) = glib::DateTime::from_unix_local(ms / 1000) else { return String::new() };
    let Ok(now) = glib::DateTime::now_local() else { return String::new() };
    let day = |d: &glib::DateTime| (d.year(), d.month(), d.day_of_month());
    if day(&dt) == day(&now) {
        return "Today".into();
    }
    if let Ok(y) = now.add_days(-1) {
        if day(&dt) == day(&y) {
            return "Yesterday".into();
        }
    }
    dt.format("%e %b %Y").ok().map(|s| s.to_string()).unwrap_or_default()
}

/// Drop ANSI CSI escape sequences (`ESC [ … final-byte`), e.g. colored log levels.
// ponytail: strips colors instead of rendering them; map SGR to TextTags if wanted.
fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut it = s.chars().peekable();
    while let Some(c) = it.next() {
        if c == '\x1b' && it.peek() == Some(&'[') {
            it.next();
            for c in it.by_ref() {
                if ('@'..='~').contains(&c) { break; }
            }
        } else {
            out.push(c);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn queue_list_is_updated_in_place_when_possible() {
        let v = |s: &str| s.chars().map(String::from).collect::<Vec<_>>();
        assert_eq!(super::run_update(&v("abc"), &v("abcd")), Some((1, 0)), "one more finished");
        assert_eq!(super::run_update(&v("abc"), &v("bcde")), Some((2, 1)), "at the cap the oldest leaves");
        assert_eq!(super::run_update(&v("abc"), &v("abc")), Some((0, 0)), "only the live jobs changed");
        assert_eq!(super::run_update(&v("abc"), &v("ac")), None, "a run deleted from the middle");
        assert_eq!(super::run_update(&v("abc"), &v("xyz")), None);
        assert_eq!(super::run_update(&v("abc"), &v("")), None);
    }

    #[test]
    fn same_json_ignores_int_float() {
        use serde_json::json;
        assert!(super::same_json(&json!({"size": [300, 100]}), &json!({"size": [300.0, 100.0]})));
        assert!(!super::same_json(&json!({"size": [300, 100]}), &json!({"size": [301.0, 100.0]})));
    }

    #[test]
    fn strip_ansi() {
        assert_eq!(super::strip_ansi("\x1b[32m[INFO]\x1b[0m hi \x1b[1;31mX"), "[INFO] hi X");
    }
}

/// One job's wall time and memory, from the DaSiWa monitor: a run that pushes the backend into
/// swap is what makes the next one slower (models are paged back in from disk).
struct RunWatch {
    t0: std::time::Instant,
    swap0: f64,
    peak_ram: f64,
    peak_swap: f64,
}

impl RunWatch {
    fn report(&self) -> String {
        let t = self.t0.elapsed().as_secs();
        let grew = (self.peak_swap - self.swap0) / 1073741824.0;
        let mut s = format!("[run] finished in {}:{:02}", t / 60, t % 60);
        if self.peak_ram > 0.0 {
            s += &format!(" · peak RAM {:.0}%", self.peak_ram);
        }
        if grew >= 1.0 {
            s += &format!(
                "\n[run] ⚠ swap grew {grew:.1} GB during this run: models were paged out, so loads (and the next run) get slower. \
                 Close memory-heavy apps or use Free memory in the CPU/RAM menu."
            );
        }
        s
    }
}

#[cfg(test)]
mod run_watch_tests {
    #[test]
    fn swap_warning() {
        let w = |g: f64| super::RunWatch { t0: std::time::Instant::now(), swap0: 1e9, peak_ram: 91.0, peak_swap: 1e9 + g * 1073741824.0 }.report();
        assert!(w(0.5).starts_with("[run] finished in 0:00 · peak RAM 91%") && !w(0.5).contains("swap grew"));
        assert!(w(3.0).contains("swap grew 3.0 GB"));
    }
}

thread_local!(static MAP_BTN: std::cell::RefCell<Option<gtk::ToggleButton>> = const { std::cell::RefCell::new(None) });

/// Minimap on/off, keeping the dock button in step (its click comes back through `toggle_minimap`).
pub fn set_minimap(on: bool) {
    canvas::set_minimap(on);
    MAP_BTN.with(|b| {
        if let Some(b) = &*b.borrow() {
            if b.is_active() != on {
                b.set_active(on);
            }
        }
    });
}
