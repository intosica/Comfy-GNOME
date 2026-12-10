// SPDX-License-Identifier: GPL-3.0-only
//! Native "D2 Progress Preview" (d2-nodes-comfyui `web/D2_ProgressPreview.js`).
//!
//! The extension floats a draggable 150×150 box over the page that shows every live sampler
//! frame (`b_preview`) and, on `execution_success`, the run's first output image (click →
//! lightbox). Its DOM box can't work in the implant page (no visible page surface → WebKit's
//! broken-image square), so it is hidden there and rebuilt here as a GTK overlay on the canvas.
//! Shown only when the pack is installed and `D2.ProgressPreview.Visible` (default true).

use adw::prelude::*;
use gtk::glib;
use std::cell::{Cell, RefCell};
use std::path::PathBuf;

pub struct D2 {
    pub root: gtk::Box,
    pic: gtk::Picture,
    title: gtk::Label,
    /// Final outputs `(caption, /view query)` — what a click opens; empty while sampling.
    pub items: RefCell<Vec<(String, String)>>,
    installed: Cell<bool>,
    enabled: Cell<bool>,
    last_prompt: RefCell<String>,
    /// Top-left in the canvas overlay, already clamped (see `clamp_pos`).
    pos: std::rc::Rc<Cell<(i32, i32)>>,
}

/// The extension keeps its position in a cookie; ours lives next to the session file.
fn pos_path() -> PathBuf {
    glib::user_config_dir().join("comfy-gnome").join("d2-progress-preview")
}

impl D2 {
    pub fn new() -> Self {
        static CSS: std::sync::Once = std::sync::Once::new();
        CSS.call_once(|| {
            let css = gtk::CssProvider::new();
            css.load_from_string(
                ".cg-d2 { background: @popover_bg_color; color: @popover_fg_color; border: 1px solid alpha(currentColor, 0.15); \
                 border-radius: 6px; padding: 4px; box-shadow: 0 2px 6px alpha(black, 0.3); } \
                 .cg-d2-handle { opacity: 0.45; margin-right: 6px; } \
                 .cg-d2-title { opacity: 0.2; font-size: 0.8em; } \
                 .cg-d2-click:hover { opacity: 0.4; }",
            );
            if let Some(d) = gtk::gdk::Display::default() {
                gtk::style_context_add_provider_for_display(&d, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
            }
        });
        let handle = gtk::Label::builder().label("⋮⋮").css_classes(["cg-d2-handle"]).tooltip_text("Drag to move").build();
        handle.set_cursor_from_name(Some("grab"));
        let pic = gtk::Picture::builder().content_fit(gtk::ContentFit::Contain).can_shrink(true).width_request(150).height_request(150).build();
        let title = gtk::Label::builder().label("D2 Progress Preview").css_classes(["cg-d2-title"]).valign(gtk::Align::End).halign(gtk::Align::Start).build();
        // A picture asks for its image's natural size; clamp both ways to the extension's 150×150.
        let clamp = |o, c: &gtk::Widget| adw::Clamp::builder().orientation(o).maximum_size(150).tightening_threshold(150).child(c).build();
        let fixed = clamp(gtk::Orientation::Vertical, clamp(gtk::Orientation::Horizontal, pic.upcast_ref()).upcast_ref());
        let body = gtk::Overlay::new();
        body.set_child(Some(&fixed));
        body.add_overlay(&title);
        let root = gtk::Box::builder().css_classes(["cg-d2"]).halign(gtk::Align::Start).valign(gtk::Align::Start).visible(false).build();
        root.append(&handle);
        root.append(&body);
        let (x, y) = std::fs::read_to_string(pos_path())
            .ok()
            .and_then(|s| {
                let mut it = s.split_whitespace().filter_map(|v| v.parse::<i32>().ok());
                Some((it.next()?, it.next()?))
            })
            .unwrap_or((50, 50));
        let pos = std::rc::Rc::new(Cell::new((x, y)));

        // Drag by the handle like the extension (`left = clientX - startX + initialLeft`): the
        // pointer is tracked in surface coordinates, which don't move with the box. GestureDrag's
        // own offsets are in the handle's coordinates, so they shift as the box moves and the
        // box drifted/pivoted instead of staying under the cursor.
        let drag = gtk::GestureDrag::new();
        let start = std::rc::Rc::new(Cell::new((0.0, 0.0, 0, 0)));
        let surface_xy = |g: &gtk::GestureDrag| g.current_event().and_then(|e| e.position());
        let (r, p, s) = (root.clone(), pos.clone(), start.clone());
        drag.connect_drag_begin(move |g, _, _| {
            g.set_state(gtk::EventSequenceState::Claimed);
            let (px, py) = surface_xy(g).unwrap_or_default();
            // Start from where it is drawn (a saved spot from a bigger window is clamped on screen
            // only), or the box would lag behind the pointer until the overshoot is used up.
            let (x0, y0) = clamp_pos(&r, p.get());
            p.set((x0, y0));
            s.set((px, py, x0, y0));
        });
        let (r, p, s) = (root.clone(), pos.clone(), start.clone());
        drag.connect_drag_update(move |g, _, _| {
            let Some((px, py)) = surface_xy(g) else { return };
            let (sx, sy, x0, y0) = s.get();
            p.set(clamp_pos(&r, (x0 + (px - sx).round() as i32, y0 + (py - sy).round() as i32)));
            r.queue_allocate();
            if let Some(parent) = r.parent() {
                parent.queue_allocate();
            }
        });
        let p = pos.clone();
        drag.connect_drag_end(move |_, _, _| {
            let path = pos_path();
            if let Some(dir) = path.parent() {
                std::fs::create_dir_all(dir).ok();
            }
            let (x, y) = p.get();
            std::fs::write(path, format!("{x} {y}")).ok();
        });
        handle.add_controller(drag);

        Self {
            root,
            pic,
            title,
            items: RefCell::new(Vec::new()),
            installed: Cell::new(false),
            enabled: Cell::new(true),
            last_prompt: RefCell::new(String::new()),
            pos,
        }
    }

    /// Place the box in `overlay` at its own position (margins can't go past the right edge:
    /// the overlay squeezes the child instead). Re-clamped on every allocation, so a smaller
    /// window pulls it back in like the extension's resize handler.
    pub fn attach(&self, overlay: &gtk::Overlay) {
        overlay.add_overlay(&self.root);
        overlay.set_clip_overlay(&self.root, true); // parked off the right edge: hidden, not drawn over the dock
        let (root, pos) = (self.root.clone(), self.pos.clone());
        overlay.connect_get_child_position(move |_, w| {
            if w != root.upcast_ref::<gtk::Widget>() {
                return None;
            }
            let (_, nat) = root.preferred_size();
            let (x, y) = clamp_pos(&root, pos.get());
            Some(gtk::gdk::Rectangle::new(x, y, nat.width(), nat.height()))
        });
    }

    fn refresh(&self) {
        self.root.set_visible(self.installed.get() && self.enabled.get());
    }

    /// The pack's script is among `/extensions`.
    pub fn set_installed(&self, on: bool) {
        self.installed.set(on);
        self.refresh();
    }

    /// `D2.ProgressPreview.Visible`.
    pub fn set_enabled(&self, on: bool) {
        self.enabled.set(on);
        self.refresh();
    }

    /// Whether frames should be decoded for it at all (no work while hidden).
    pub fn active(&self) -> bool {
        self.root.is_visible()
    }

    /// Show a texture; `clickable` only for finished outputs.
    pub fn show(&self, tex: Option<&gtk::gdk::Texture>, clickable: bool) {
        self.pic.set_paintable(tex);
        self.title.set_visible(tex.is_none());
        if clickable && tex.is_some() {
            self.pic.add_css_class("cg-d2-click");
            self.pic.set_cursor_from_name(Some("pointer"));
        } else {
            self.pic.remove_css_class("cg-d2-click");
            self.pic.set_cursor_from_name(None);
        }
    }

    /// A live frame: the extension resets its output list while sampling.
    pub fn frame(&self, tex: &gtk::gdk::Texture) {
        self.items.borrow_mut().clear();
        self.show(Some(tex), false);
    }

    /// `execution_success` arrives once per prompt; repeats are ignored like the extension does.
    pub fn new_prompt(&self, id: &str) -> bool {
        !id.is_empty() && self.last_prompt.replace(id.to_owned()) != id
    }

    pub fn picture(&self) -> &gtk::Picture {
        &self.pic
    }
}

/// Allowed spots: fully inside the canvas, except it may slide off the right edge until only the
/// grip tab (handle + its gap) is left showing, so it can be parked out of the way.
fn clamp_pos(root: &gtk::Box, (x, y): (i32, i32)) -> (i32, i32) {
    let Some(parent) = root.parent() else { return (x.max(0), y.max(0)) };
    let (pw, ph) = (parent.width(), parent.height());
    if pw <= 0 || ph <= 0 {
        return (x.max(0), y.max(0)); // not laid out yet; keep the saved spot
    }
    let (_, nat) = root.preferred_size();
    let tab = root
        .first_child()
        .and_then(|h| h.compute_bounds(root))
        .map_or(24, |b| (b.x() + b.width()).ceil() as i32 + 6);
    (x.clamp(0, (pw - tab).max(0)), y.clamp(0, (ph - nat.height()).max(0)))
}
