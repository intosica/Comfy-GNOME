// SPDX-License-Identifier: GPL-3.0-only
//! Retained drawing for the canvas. Painting a big workflow with cairo takes 30–60 ms of CPU, and
//! a `gtk::DrawingArea` repeats all of it for every frame of a pan. Here the scene is painted once
//! into tiles kept as GPU textures: panning only moves them, an edit repaints the tiles it touches,
//! and a zoom shows them scaled until the wheel rests.
//!
//! What is stale is tracked fail-safe: [`Shared::borrow_mut`] drops every tile. Paths that know
//! better (pan, hover, node drag, live previews) take [`Shared::quiet`] and report the canvas
//! rects they changed with [`Shared::damage`].

use super::{bench, dom_rows, draw, draw_minimap, draw_top, minimap, State, View};
use adw::{gdk, glib, gtk, prelude::*};
use gtk::graphene::Rect;
use std::cell::{Cell, OnceCell, Ref, RefCell, RefMut};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Tile side in device pixels.
const D: i32 = 256;
/// How long after the last wheel step a zoom counts as finished and is painted sharp.
const ZOOM_REST: Duration = Duration::from_millis(120);
/// A full repaint cheaper than this (ms) is simply done on every zoom step.
const CHEAP: f64 = 8.0;
/// Frames the followers (toolbars over the canvas) keep running after the last redraw.
const FOLLOW_FRAMES: u32 = 30;

type Key = (i32, i32);

#[derive(Default)]
pub(super) struct Tiles {
    zoom: f64,
    /// Device pixels per logical pixel.
    scale: f64,
    rev: u64,
    map: HashMap<Key, gdk::Texture>,
    /// Canvas rects repainted next frame.
    damage: Vec<[f64; 4]>,
    /// Tile range of the last frame.
    shown: Option<[i32; 4]>,
    /// The last full repaint, ms.
    cost: f64,
    mini: Option<(u64, gdk::Texture)>,
    /// Extension rows `(node, widget)` and whether the page covered them when last painted.
    covered: HashMap<(String, String), bool>,
}

/// Where the tiles go on screen: factor, origin and tile side in logical px, visible index range.
pub(super) struct Place {
    k: f64,
    origin: (f64, f64),
    side: f64,
    range: [i32; 4],
}

impl Tiles {
    fn drop_all(&mut self) {
        self.map.clear();
        self.damage.clear();
        self.mini = None;
    }

    /// Bring every tile visible through `v` up to date. `zooming`: old tiles may be shown scaled.
    pub(super) fn ensure(&mut self, s: &State, rev: u64, v: View, (w, h): (f64, f64), scale: f64, zooming: bool) -> Place {
        let stale = self.rev != rev || self.scale != scale || self.map.is_empty();
        let k = v.zoom / self.zoom.max(1e-9);
        let stretch = !stale && v.zoom != self.zoom && zooming && self.cost > CHEAP && (0.5..=2.0).contains(&k);
        let full = stale || (v.zoom != self.zoom && !stretch);
        let t = f64::from(D) / scale;
        if full {
            self.map.clear();
            self.damage.clear();
            (self.zoom, self.scale, self.rev) = (v.zoom, scale, rev);
        } else {
            for r in std::mem::take(&mut self.damage) {
                let at = |p: f64| (p * self.zoom / t).floor() as i32;
                let (i0, j0, i1, j1) = (at(r[0]), at(r[1]), at(r[0] + r[2]), at(r[1] + r[3]));
                self.map.retain(|&(i, j), _| i < i0 || i > i1 || j < j0 || j > j1);
            }
        }
        let k = v.zoom / self.zoom;
        // Whole device pixels while unscaled: the texture is copied, never resampled.
        let snap = |o: f64| if k == 1.0 { (o * scale).round() / scale } else { o };
        let (origin, side) = ((snap(v.offset.0), snap(v.offset.1)), t * k);
        let at = |p: f64, o: f64| ((p - o) / side).floor() as i32;
        let range = [at(0.0, origin.0), at(0.0, origin.1), at(w - 0.01, origin.0), at(h - 0.01, origin.1)];
        let t0 = Instant::now();
        for (i, j, n, m) in blocks(range, |k| !self.map.contains_key(&k)) {
            self.paint(s, (i, j), (n, m));
        }
        if full {
            self.cost = bench::ms(t0);
        }
        self.shown = Some(range);
        // Keep a margin around the view, so panning back is free; the rest goes.
        let [i0, j0, i1, j1] = range;
        if self.map.len() > 2 * ((i1 - i0 + 1) * (j1 - j0 + 1)).max(1) as usize {
            self.map.retain(|&(i, j), _| i >= i0 - 1 && i <= i1 + 1 && j >= j0 - 1 && j <= j1 + 1);
        }
        Place { k, origin, side, range }
    }

    /// Paint tiles just outside the view while time is left (`ms`), so the next pan finds them.
    fn prefetch(&mut self, s: &State, rev: u64, ms: f64) {
        let Some([i0, j0, i1, j1]) = self.shown.filter(|_| self.rev == rev && self.zoom == s.view.zoom && self.damage.is_empty() && !self.map.is_empty()) else { return };
        let t0 = Instant::now();
        for (i, j) in (j0 - 1..=j1 + 1).flat_map(|j| (i0 - 1..=i1 + 1).map(move |i| (i, j))) {
            if bench::ms(t0) > ms {
                return;
            }
            if !self.map.contains_key(&(i, j)) {
                self.paint(s, (i, j), (1, 1));
            }
        }
    }

    /// Paint `n`×`m` tiles from `(i, j)` in one go and cut them apart.
    fn paint(&mut self, s: &State, (i, j): Key, (n, m): Key) {
        let t = f64::from(D) / self.scale;
        let v = View { zoom: self.zoom, offset: (-f64::from(i) * t, -f64::from(j) * t) };
        let Some((data, stride)) = raster(n * D, m * D, self.scale, |cr| draw(cr, s, v, f64::from(n) * t, f64::from(m) * t)) else { return };
        let row = D as usize * 4;
        for b in 0..m {
            for a in 0..n {
                let mut px = Vec::with_capacity(row * D as usize);
                for y in 0..D {
                    let at = (b * D + y) as usize * stride + a as usize * row;
                    px.extend_from_slice(&data[at..at + row]);
                }
                self.map.insert((i + a, j + b), texture(px, D, D, row));
            }
        }
    }

    #[cfg(test)]
    pub(super) fn damage_for_test(&mut self, d: Vec<[f64; 4]>) {
        self.damage.extend(d);
    }

    #[cfg(test)]
    pub(super) fn len(&self) -> usize {
        self.map.len()
    }
}

/// Cover the tiles of `range` for which `miss` holds with rectangles `(i, j, columns, rows)`.
fn blocks([i0, j0, i1, j1]: [i32; 4], miss: impl Fn(Key) -> bool) -> Vec<(i32, i32, i32, i32)> {
    let mut left: std::collections::BTreeSet<(i32, i32)> = (j0..=j1).flat_map(|j| (i0..=i1).map(move |i| (j, i))).filter(|&(j, i)| miss((i, j))).collect();
    let mut out = Vec::new();
    while let Some(&(j, i)) = left.first() {
        let n = (0..).take_while(|n| left.contains(&(j, i + n))).count() as i32;
        let m = (0..).take_while(|m| (0..n).all(|a| left.contains(&(j + m, i + a)))).count() as i32;
        for b in 0..m {
            for a in 0..n {
                left.remove(&(j + b, i + a));
            }
        }
        out.push((i, j, n, m));
    }
    out
}

/// Run `f` on a fresh `w`×`h` px image; its bytes and stride.
fn raster(w: i32, h: i32, scale: f64, f: impl FnOnce(&gtk::cairo::Context)) -> Option<(Vec<u8>, usize)> {
    let mut img = gtk::cairo::ImageSurface::create(gtk::cairo::Format::ARgb32, w, h).ok()?;
    {
        let cr = gtk::cairo::Context::new(&img).ok()?;
        cr.scale(scale, scale);
        f(&cr);
    }
    let stride = img.stride() as usize;
    let data = img.data().ok()?.to_vec();
    Some((data, stride))
}

/// `img` as a texture at most `max` px a side.
pub(super) fn thumbnail(img: &gtk::cairo::ImageSurface, max: f64) -> Option<gdk::Texture> {
    let (iw, ih) = (f64::from(img.width()), f64::from(img.height()));
    let k = (max / iw).min(max / ih).min(1.0);
    let (w, h) = (((iw * k).round() as i32).max(1), ((ih * k).round() as i32).max(1));
    let (px, stride) = raster(w, h, k, |cr| {
        if cr.set_source_surface(img, 0.0, 0.0).is_ok() {
            cr.paint().ok();
        }
    })?;
    Some(texture(px, w, h, stride))
}

fn texture(px: Vec<u8>, w: i32, h: i32, stride: usize) -> gdk::Texture {
    // Cairo's native-endian ARGB32, premultiplied.
    let f = if cfg!(target_endian = "little") { gdk::MemoryFormat::B8g8r8a8Premultiplied } else { gdk::MemoryFormat::A8r8g8b8Premultiplied };
    gdk::MemoryTexture::new(w, h, f, &glib::Bytes::from_owned(px), stride).upcast()
}

/// The canvas state plus what is known about its pixels.
#[derive(Default)]
pub(super) struct Shared {
    state: RefCell<State>,
    /// Bumped by every change that may alter any pixel of the scene.
    rev: Cell<u64>,
    /// The same, partial changes included (the minimap repaints as a whole).
    any: Cell<u64>,
    tiles: RefCell<Tiles>,
    zoomed: Cell<Option<Instant>>,
    rest: RefCell<Option<glib::SourceId>>,
    follow: RefCell<Vec<Rc<dyn Fn()>>>,
    ticking: Cell<bool>,
    still: Cell<u32>,
}

impl Shared {
    pub fn borrow(&self) -> Ref<'_, State> {
        self.state.borrow()
    }

    /// For edits: every tile is painted again.
    pub fn borrow_mut(&self) -> RefMut<'_, State> {
        self.touch();
        self.state.borrow_mut()
    }

    /// For changes that show nowhere in the scene (view, pointer, overlays) or are reported
    /// with [`Self::damage`].
    pub fn quiet(&self) -> RefMut<'_, State> {
        self.state.borrow_mut()
    }

    pub fn touch(&self) {
        self.rev.set(self.rev.get() + 1);
        self.any.set(self.any.get() + 1);
    }

    /// Canvas rects whose pixels changed.
    pub fn damage(&self, rects: Vec<[f64; 4]>) {
        if !rects.is_empty() {
            self.any.set(self.any.get() + 1);
            self.tiles.borrow_mut().damage.extend(rects);
        }
    }

    /// A wheel step changed the zoom.
    pub fn zoom_step(&self) {
        self.zoomed.set(Some(Instant::now()));
    }

    /// Hidden tabs hold no textures.
    pub fn release(&self) {
        self.tiles.borrow_mut().drop_all();
    }

    pub fn follow(&self, f: Rc<dyn Fn()>) {
        self.follow.borrow_mut().push(f);
    }

    /// Run the followers each frame until the canvas has been still for a while. An endless tick
    /// callback would keep the whole window's frame clock spinning while nothing happens.
    fn run_followers(self: &Rc<Self>, area: &Area) {
        self.still.set(0);
        if self.ticking.replace(true) {
            return;
        }
        let (me, area) = (self.clone(), area.clone());
        glib::idle_add_local_once(move || {
            area.add_tick_callback(move |_, _| {
                let f = me.follow.borrow().clone();
                f.iter().for_each(|f| f());
                me.tiles.borrow_mut().prefetch(&me.state.borrow(), me.rev.get(), 4.0);
                me.still.set(me.still.get() + 1);
                if me.still.get() > FOLLOW_FRAMES {
                    me.ticking.set(false);
                    return glib::ControlFlow::Break;
                }
                glib::ControlFlow::Continue
            });
        });
    }

    fn snapshot(self: &Rc<Self>, area: &Area, snap: &gtk::Snapshot) {
        let (w, h) = (f64::from(area.width()), f64::from(area.height()));
        if w < 1.0 || h < 1.0 {
            return;
        }
        let t0 = Instant::now();
        let s = self.state.borrow();
        let mut tiles = self.tiles.borrow_mut();
        // First: decides which rows the page covers this frame (`implant::covers`).
        let (rows, holes) = dom_rows(&s, w, h);
        let seen: Vec<_> = rows.iter().map(|r| (r.0.clone(), r.1.clone(), s.view.to_canvas((r.2, r.3)), (r.4, r.5))).collect();
        crate::implant::layout(area.upcast_ref(), rows, holes, s.view.offset, s.view.zoom);
        for (id, name, p, z) in seen {
            let on = crate::implant::covers(&id, &name);
            if tiles.covered.insert((id, name), on) != Some(on) {
                tiles.damage.push([p.0, p.1, z.0, z.1]);
            }
        }

        let scale = area.native().and_then(|n| n.surface()).map_or(1.0, |s| s.scale()).max(1.0);
        let zooming = self.zoomed.get().is_some_and(|t| t.elapsed() < ZOOM_REST);
        let p = tiles.ensure(&s, self.rev.get(), s.view, (w, h), scale, zooming);
        if p.k != 1.0 {
            // Shown scaled: once more, sharp, when the wheel rests.
            let a = area.clone();
            let id = glib::timeout_add_local_once(ZOOM_REST + Duration::from_millis(10), {
                let me = self.clone();
                move || {
                    me.rest.take();
                    a.queue_draw();
                }
            });
            if let Some(old) = self.rest.replace(Some(id)) {
                old.remove();
            }
        }
        let rect = |x: f64, y: f64, w: f64, h: f64| Rect::new(x as f32, y as f32, w as f32, h as f32);
        snap.push_clip(&rect(0.0, 0.0, w, h));
        let bg = crate::theme::current().comfy("bg-color", 0x202020);
        let c = |b: u32| ((bg >> b) & 0xff) as f32 / 255.0;
        snap.append_color(&gdk::RGBA::new(c(16), c(8), c(0), 1.0), &rect(0.0, 0.0, w, h));
        let [i0, j0, i1, j1] = p.range;
        for j in j0..=j1 {
            for i in i0..=i1 {
                if let Some(t) = tiles.map.get(&(i, j)) {
                    snap.append_texture(t, &rect(p.origin.0 + f64::from(i) * p.side, p.origin.1 + f64::from(j) * p.side, p.side, p.side));
                }
            }
        }
        if let Some((r, _)) = minimap(&s, w, h) {
            // The card's shadow reaches past its rect.
            let (mw, mh) = (r[2] + 4.0, r[3] + 6.0);
            if tiles.mini.as_ref().is_none_or(|m| m.0 != self.any.get()) {
                let (pw, ph) = ((mw * scale).ceil() as i32, (mh * scale).ceil() as i32);
                tiles.mini = raster(pw, ph, scale, |cr| {
                    cr.translate(-r[0], -r[1]);
                    draw_minimap(cr, &s, w, h);
                })
                .map(|(px, stride)| (self.any.get(), texture(px, pw, ph, stride)));
            }
            if let Some((_, t)) = &tiles.mini {
                snap.append_texture(t, &rect(r[0], r[1], f64::from(t.width()) / scale, f64::from(t.height()) / scale));
            }
        }
        // What moves on its own (dragged wire, rubber band, view frame, HUD): small cairo nodes.
        draw_top(&s, w, h, |r, f| {
            // Only the visible part: a wire dragged far off screen must not make a huge surface.
            let (x0, y0, x1, y1) = (r[0].max(0.0).floor(), r[1].max(0.0).floor(), (r[0] + r[2]).min(w).ceil(), (r[1] + r[3]).min(h).ceil());
            if x1 > x0 && y1 > y0 {
                f(&snap.append_cairo(&rect(x0, y0, x1 - x0, y1 - y0)));
            }
        });
        snap.pop();
        bench::add(|b| b.draw += bench::ms(t0));
        drop((s, tiles));
        self.run_followers(area);
    }
}

mod imp {
    use super::*;
    use gtk::subclass::prelude::*;

    #[derive(Default)]
    pub struct Area {
        pub(in crate::canvas) shared: OnceCell<Rc<Shared>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Area {
        const NAME: &'static str = "CgCanvasArea";
        type Type = super::Area;
        type ParentType = gtk::DrawingArea;
    }

    impl ObjectImpl for Area {}
    impl DrawingAreaImpl for Area {}
    impl WidgetImpl for Area {
        fn snapshot(&self, snap: &gtk::Snapshot) {
            if let Some(s) = self.shared.get() {
                s.snapshot(&self.obj(), snap);
            }
            // Popovers are parented to the canvas; they draw on their own surface.
        }
        fn unmap(&self) {
            self.parent_unmap();
            if let Some(s) = self.shared.get() {
                s.release();
            }
        }
    }
}

glib::wrapper! {
    pub struct Area(ObjectSubclass<imp::Area>) @extends gtk::DrawingArea, gtk::Widget, @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl Area {
    pub(super) fn new(shared: &Rc<Shared>) -> Self {
        let a: Self = glib::Object::builder().property("hexpand", true).property("vexpand", true).property("focusable", true).build();
        a.imp_shared(shared.clone());
        a
    }

    fn imp_shared(&self, s: Rc<Shared>) {
        use gtk::subclass::prelude::ObjectSubclassIsExt;
        let _ = self.imp().shared.set(s);
    }
}

/// Repaint the canvas `w` from scratch: something outside its state changed (theme, a setting,
/// rows the extension page covers).
pub fn repaint(w: &impl IsA<gtk::Widget>) {
    use gtk::subclass::prelude::ObjectSubclassIsExt;
    if let Some(s) = w.upcast_ref::<gtk::Widget>().downcast_ref::<Area>().and_then(|a| a.imp().shared.get()) {
        s.touch();
    }
    w.queue_draw();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocks_cover_exactly_the_missing_tiles() {
        let have = [(1, 1), (0, 2)];
        let b = blocks([0, 0, 3, 2], |k| !have.contains(&k));
        let mut got: Vec<Key> = b.iter().flat_map(|&(i, j, n, m)| (0..m).flat_map(move |y| (0..n).map(move |x| (i + x, j + y)))).collect();
        let n = got.len();
        got.sort_unstable();
        got.dedup();
        assert_eq!((n, got.len()), (10, 10), "no tile twice, none forgotten");
        assert!(have.iter().all(|k| !got.contains(k)));
        assert_eq!(blocks([0, 0, 3, 2], |_| true), [(0, 0, 4, 3)], "a full repaint is one surface");
    }
}
