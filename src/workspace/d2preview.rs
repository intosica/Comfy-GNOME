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
        root.set_margin_start(x.max(0));
        root.set_margin_top(y.max(0));

        // Drag by the handle, like the extension (clamped to the canvas, saved on release).
        let drag = gtk::GestureDrag::new();
        let start = std::rc::Rc::new(Cell::new((0, 0)));
        let (r, s) = (root.clone(), start.clone());
        drag.connect_drag_begin(move |_, _, _| s.set((r.margin_start(), r.margin_top())));
        let (r, s) = (root.clone(), start.clone());
        drag.connect_drag_update(move |_, dx, dy| {
            let (x0, y0) = s.get();
            let p = r.parent();
            let (pw, ph) = p.map_or((i32::MAX, i32::MAX), |p| (p.width(), p.height()));
            r.set_margin_start((x0 + dx as i32).clamp(0, (pw - r.width()).max(0)));
            r.set_margin_top((y0 + dy as i32).clamp(0, (ph - r.height()).max(0)));
        });
        let r = root.clone();
        drag.connect_drag_end(move |_, _, _| {
            let p = pos_path();
            if let Some(dir) = p.parent() {
                std::fs::create_dir_all(dir).ok();
            }
            std::fs::write(p, format!("{} {}", r.margin_start(), r.margin_top())).ok();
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
        }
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
