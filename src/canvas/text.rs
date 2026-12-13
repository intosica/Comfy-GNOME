// SPDX-License-Identifier: GPL-3.0-only
//! Text drawing/measuring through pangocairo, so emoji, box-drawing and other symbols
//! get font fallback (cairo's "toy" text API shows tofu for them).
//!
//! Drop-in for `cr.show_text` / `cr.text_extents`: the size comes from the context's
//! current font size (`cr.set_font_size`) and drawing starts at the baseline-left
//! of the current point.

use gtk::cairo::Context;
use gtk::glib::translate::ToGlibPtr;
use adw::gtk;
use std::os::raw::{c_char, c_int, c_void};

type Layout = *mut c_void;

#[link(name = "pangocairo-1.0")]
#[link(name = "pango-1.0")]
#[link(name = "gobject-2.0")]
extern "C" {
    fn pango_cairo_create_layout(cr: *mut c_void) -> Layout;
    fn pango_cairo_show_layout(cr: *mut c_void, l: Layout);
    fn pango_cairo_update_layout(cr: *mut c_void, l: Layout);
    fn pango_layout_set_text(l: Layout, text: *const c_char, len: c_int);
    fn pango_layout_get_pixel_size(l: Layout, w: *mut c_int, h: *mut c_int);
    fn pango_layout_get_baseline(l: Layout) -> c_int;
    fn pango_layout_set_font_description(l: Layout, d: *const c_void);
    fn pango_font_description_new() -> *mut c_void;
    fn pango_font_description_set_family(d: *mut c_void, f: *const c_char);
    fn pango_font_description_set_absolute_size(d: *mut c_void, s: f64);
    fn pango_font_description_free(d: *mut c_void);
    fn g_object_unref(o: *mut c_void);
}

fn size(cr: &Context) -> f64 {
    let m = cr.font_matrix();
    (m.yy().abs()).max(1.0)
}

fn layout(cr: &Context, s: &str) -> Layout {
    unsafe {
        let l = pango_cairo_create_layout(cr.to_glib_none().0 as *mut c_void);
        let d = pango_font_description_new();
        pango_font_description_set_family(d, c"Sans".as_ptr());
        pango_font_description_set_absolute_size(d, size(cr) * 1024.0);
        pango_layout_set_font_description(l, d);
        pango_font_description_free(d);
        pango_layout_set_text(l, s.as_ptr() as *const c_char, s.len() as c_int);
        l
    }
}

// Shaping text is most of a frame's cost (a long prompt wraps by measuring every growing line),
// and the same strings come back every frame: keep widths and shaped layouts per (size, text).
// ponytail: whole cache dropped when it fills up; an LRU if big workflows thrash it.
const CAP: usize = 4096;
type Key = (u64, String);
thread_local! {
    static WIDTHS: std::cell::RefCell<std::collections::HashMap<Key, f64>> = Default::default();
    static LAYOUTS: std::cell::RefCell<std::collections::HashMap<Key, Layouts>> = Default::default();
}

/// Owned PangoLayout pointer, unref'd on drop.
struct Layouts(Layout);
impl Drop for Layouts {
    fn drop(&mut self) {
        unsafe { g_object_unref(self.0) }
    }
}

/// Width in pixels of `s` at the context's font size.
pub fn width(cr: &Context, s: &str) -> f64 {
    if s.is_empty() {
        return 0.0;
    }
    let key = (size(cr).to_bits(), s.to_owned());
    if let Some(w) = WIDTHS.with_borrow(|c| c.get(&key).copied()) {
        return w;
    }
    let w = unsafe {
        let l = layout(cr, s);
        let (mut w, mut h) = (0, 0);
        pango_layout_get_pixel_size(l, &mut w, &mut h);
        g_object_unref(l);
        w as f64
    };
    WIDTHS.with_borrow_mut(|c| {
        if c.len() >= CAP {
            c.clear();
        }
        c.insert(key, w);
    });
    w
}

thread_local!(static FIND: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) });

/// Ctrl+F query (lower case, empty = off): every drawn occurrence gets a marker behind it.
pub fn set_find(q: &str) {
    FIND.with_borrow_mut(|f| *f = q.to_lowercase());
}

/// Draw `s` with its baseline-left at the current point.
pub fn show(cr: &Context, s: &str) {
    if s.is_empty() {
        return;
    }
    let Some((x, y)) = cr.current_point().ok() else { return };
    FIND.with_borrow(|q| {
        // ponytail: byte offsets only line up when lower-casing keeps the length (ASCII-ish text).
        let low = s.to_lowercase();
        if q.is_empty() || low.len() != s.len() || !low.contains(q.as_str()) {
            return;
        }
        let (src, sz) = (cr.source(), size(cr));
        cr.set_source_rgba(1.0, 0.84, 0.0, 0.55);
        for (b, _) in low.match_indices(q.as_str()) {
            cr.rectangle(x + width(cr, &s[..b]), y - sz * 0.9, width(cr, &s[b..b + q.len()]), sz * 1.2);
            cr.fill().ok();
        }
        cr.set_source(&src).ok();
    });
    let key = (size(cr).to_bits(), s.to_owned());
    LAYOUTS.with_borrow_mut(|c| unsafe {
        let raw = cr.to_glib_none().0 as *mut c_void;
        let l = match c.get(&key) {
            // Re-targets the cached layout at this frame's context; shaping is redone only
            // if the scale/font options changed (panning keeps it).
            Some(l) => {
                pango_cairo_update_layout(raw, l.0);
                l.0
            }
            None => {
                if c.len() >= CAP {
                    c.clear();
                }
                let l = layout(cr, s);
                c.insert(key, Layouts(l));
                l
            }
        };
        let base = pango_layout_get_baseline(l) as f64 / 1024.0;
        cr.move_to(x, y - base);
        pango_cairo_show_layout(raw, l);
        cr.move_to(x, y);
    });
}

/// Widest of `lines` at font size `px`, without a drawing context (layout code).
pub fn measure<'a>(px: f64, lines: impl IntoIterator<Item = &'a str>) -> f64 {
    let Ok(surf) = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, 1, 1) else { return 0.0 };
    let Ok(cr) = Context::new(&surf) else { return 0.0 };
    cr.set_font_size(px);
    lines.into_iter().map(|l| width(&cr, l)).fold(0.0, f64::max)
}
