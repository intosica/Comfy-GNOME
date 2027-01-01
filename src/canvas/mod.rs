// SPDX-License-Identifier: GPL-3.0-only
// Link-curve routing adapted from Helvum `src/ui/graph/graph_view.rs`
// (c) 2021 Tom A. Wagner, GPL-3.0-only. Node metrics mirror ComfyUI_frontend
// litegraph defaults (LiteGraphGlobal.ts: NODE_TITLE_HEIGHT=30, NODE_SLOT_HEIGHT=20).
//
//! Node canvas on a single `gtk::DrawingArea`, painted into cached tiles (`tiles.rs`).
//!
//! Unlike Helvum (one GtkWidget per node/port), everything is painted with cairo
//! and hit-tested in canvas space. ComfyUI graphs reach hundreds of nodes; one
//! widget per node would cost layout passes and X11 input-region churn.

mod attention;
pub mod bench;
mod tiles;
pub mod transform;
pub mod text;
pub mod widgets;

use adw::{gdk, gtk, prelude::*};
use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::f64::consts::PI;
use serde_json::Value;
use std::rc::Rc;
use std::time::Duration;
use transform::View;
pub use tiles::repaint;
use tiles::Shared;
use widgets::{WKind, Widget, Zone};

const TITLE_H: f64 = 30.0;
const SLOT_H: f64 = 20.0;
/// Resize triangle leg, screen px (node and group corners).
const GRIP: f64 = 16.0;
const GRID: f64 = 20.0;
/// Below this zoom nodes are drawn as bare boxes (no title text, sockets, widgets, grip).
const DETAIL_ZOOM: f64 = 0.4;

/// A node socket: label text plus the socket type (drives colour and link validity).
#[derive(Default, Clone)]
pub struct Slot {
    pub label: String,
    pub ty: String,
    /// Optional input: drawn with a hollow centre like litegraph's HollowCircle.
    pub opt: bool,
    /// List output (`output_is_list`): drawn as litegraph's 3×3 grid instead of a dot.
    pub list: bool,
}

#[derive(Default, Clone)]
pub struct Node {
    /// Workflow node id (opaque to the canvas; reported back on activation).
    pub id: String,
    pub title: String,
    pub pos: (f64, f64),
    pub size: (f64, f64),
    pub inputs: Vec<Slot>,
    pub outputs: Vec<Slot>,
    /// Editable rows drawn below the slots.
    pub widgets: Vec<Widget>,
    /// Image preview keys (`/view` query strings) drawn in the leftover body space.
    pub images: Vec<String>,
    /// Drawn over the first image: a tinted mask (image key, alpha = mask) and numbered boxes.
    pub overlay: Option<Overlay>,
    // Layout cache (`relayout`): socket y offsets and widget rects, relative to `pos`.
    pub ins_y: Vec<f64>,
    pub outs_y: Vec<f64>,
    pub rows: Vec<[f64; 4]>,
    pub img_rect: Option<[f64; 4]>,
    pub color: Option<u32>,
    pub bgcolor: Option<u32>,
    /// litegraph mode: 2 = muted, 4 = bypassed.
    pub mode: i64,
    pub collapsed: bool,
    /// `flags.pinned`: drawn with a pin marker and never dragged.
    pub pinned: bool,
    /// Subgraph instance: drawn with a marker, double-click opens it.
    pub subgraph: bool,
    /// litegraph `shape`: 1 box, 2 round (default), 4 card.
    pub shape: i64,
    /// Hover tooltip (registry description).
    pub tip: String,
    /// Reroute: drawn as a bare pill with a socket at each end.
    pub reroute: bool,
    /// rgthree "Label" node: only its title, as free text.
    pub label: Option<Label>,
    /// Subgraph boundary (litegraph SubgraphInputNode / SubgraphOutputNode): `Some(false)` the
    /// Inputs side (sockets on its right), `Some(true)` the Outputs side (sockets on its left).
    /// Drawn as a bracket with labelled sockets, no title bar, never resized or collapsed.
    pub io: Option<bool>,
}

/// litegraph `SubgraphIONodeBase.roundedRadius` (bracket corner) and `minWidth`.
const IO_R: f64 = 14.0;
const IO_MIN_W: f64 = 100.0;

/// rgthree Label properties: `fontSize`, `fontColor`, `backgroundColor`, `textAlign`, `padding`.
#[derive(Clone)]
pub struct Label {
    pub size: f64,
    pub color: u32,
    pub bg: Option<u32>,
    /// 0 left, 0.5 center, 1 right.
    pub align: f64,
    pub pad: f64,
}

/// Region boxes (normalised to the picture) and a painted mask over a node's preview.
#[derive(Default, Clone)]
pub struct Overlay {
    pub mask: Option<String>,
    /// Tint where the node's own picture is transparent (Load Image after "Open in Mask Editor").
    pub alpha_mask: bool,
    /// x, y, w, h and whether it is a red subtraction box.
    pub boxes: Vec<([f64; 4], bool)>,
}

/// Box colours shared with the mask editor. No red: that is CUT_COLOR's alone.
pub const CUT_COLOR: u32 = 0xff1744;
pub const BOX_COLORS: [u32; 8] = [0x7c4dff, 0x40c4ff, 0xffd740, 0x69f0ae, 0xe040fb, 0xff9100, 0x18ffff, 0xb2ff59];

#[derive(Clone)]
pub struct Group {
    pub title: String,
    pub rect: [f64; 4],
    pub color: Option<u32>,
}

impl Node {
    /// Drawn as a title-bar pill only.
    fn flat(&self) -> bool {
        self.collapsed || self.reroute
    }
    fn body_h(&self) -> f64 {
        if self.flat() { 0.0 } else { self.size.1 }
    }
    fn contains(&self, (x, y): (f64, f64)) -> bool {
        if self.io.is_some() {
            return x >= self.pos.0 && x <= self.pos.0 + self.size.0 && y >= self.pos.1 && y <= self.pos.1 + self.size.1;
        }
        x >= self.pos.0 && x <= self.pos.0 + self.size.0 && y >= self.pos.1 - TITLE_H && y <= self.pos.1 + self.body_h()
    }
    /// `pos` is the top-left of the body; the title bar sits above it (litegraph convention).
    fn slot_pos(&self, output: bool, i: usize) -> (f64, f64) {
        if self.io.is_some() {
            // Rows of NODE_SLOT_HEIGHT from the top curve; the dot half a row in from the anchor.
            let y = self.pos.1 + IO_R + (i as f64 + 0.5) * SLOT_H;
            let x = if output { self.pos.0 + self.size.0 - IO_R - SLOT_H / 2.0 } else { self.pos.0 + IO_R + SLOT_H / 2.0 };
            return (x, y);
        }
        if self.flat() {
            let x = if output { self.pos.0 + self.size.0 } else { self.pos.0 };
            return (x, self.pos.1 - TITLE_H / 2.0);
        }
        let x = if output { self.pos.0 + self.size.0 } else { self.pos.0 };
        let y = if output { &self.outs_y } else { &self.ins_y };
        (x, self.pos.1 + y.get(i).copied().unwrap_or((i as f64 + 0.7) * SLOT_H))
    }

    /// Lay out sockets and widget rows; grows `size.1` to fit, never shrinks.
    /// Inputs shadowed by a widget put their socket on the widget's row.
    pub fn relayout(&mut self) {
        if self.io.is_some() {
            // litegraph `SubgraphIONodeBase.arrange`: widest label + a row, and one row per
            // socket (the trailing empty one included) between the two curves.
            let slots = if self.io == Some(true) { &self.inputs } else { &self.outputs };
            let w = text::measure(12.0, slots.iter().map(|s| s.label.as_str())) + SLOT_H;
            self.size = (w.max(IO_MIN_W) + 2.0 * IO_R, slots.len() as f64 * SLOT_H + 2.0 * IO_R);
            return;
        }
        let mut shadow = vec![false; self.inputs.len()];
        for i in self.widgets.iter().filter_map(|w| w.input) {
            if let Some(s) = shadow.get_mut(i) {
                *s = true;
            }
        }
        let mut k = 0.0;
        self.ins_y = shadow
            .iter()
            .map(|&sh| {
                let y = (k + 0.7) * SLOT_H;
                if !sh { k += 1.0; }
                y
            })
            .collect();
        self.outs_y = (0..self.outputs.len()).map(|j| (j as f64 + 0.7) * SLOT_H).collect();
        let y0 = k.max(self.outputs.len() as f64) * SLOT_H + if self.widgets.is_empty() { 0.0 } else { widgets::GAP };
        // Text boxes and DOM widgets share the node's spare height (litegraph does the same
        // for DOM widgets: min height + an equal share of what's left).
        let grows = |w: &Widget| w.multiline() || matches!(w.kind, WKind::Dom(_));
        let flex = self.widgets.iter().filter(|w| grows(w)).count();
        let rw = self.size.0 - 20.0;
        let hs: Vec<f64> = self.widgets.iter().map(|w| if w.multiline() { widgets::MULTI_MIN } else { widgets::row_height(w, rw) }).collect();
        let fixed: f64 = hs.iter().map(|h| h + widgets::GAP).sum();
        let img = if !self.images.is_empty() { 80.0 } else { 0.0 };
        let min_h = y0 + fixed + img + if self.widgets.is_empty() && img == 0.0 { 8.0 } else { 2.0 };
        self.size.1 = self.size.1.max(min_h);
        let extra = if flex > 0 { (self.size.1 - min_h) / flex as f64 } else { 0.0 };
        self.rows.clear();
        let mut cur = y0;
        for (w, hh) in self.widgets.iter().zip(&hs) {
            let h = if grows(w) { hh + extra } else { *hh };
            self.rows.push([10.0, cur, self.size.0 - 20.0, h]);
            if let Some(y) = w.input.and_then(|i| self.ins_y.get_mut(i)) {
                *y = cur + widgets::ROW_H / 2.0;
            }
            cur += h + widgets::GAP;
        }
        self.img_rect = (!self.images.is_empty()).then(|| [10.0, cur, self.size.0 - 20.0, (self.size.1 - cur - 6.0).max(20.0)]);
    }

    fn row(&self, i: usize) -> [f64; 4] {
        let r = self.rows[i];
        [self.pos.0 + r[0], self.pos.1 + r[1], r[2], r[3]]
    }

    /// Interactive widget row under canvas point `c`, with the zone hit.
    fn widget_at(&self, c: (f64, f64)) -> Option<(usize, Zone)> {
        if self.flat() {
            return None;
        }
        self.widgets.iter().enumerate().find_map(|(i, w)| {
            if matches!(w.kind, WKind::Label | WKind::ReadOnly | WKind::Dom(_)) || i >= self.rows.len() {
                return None;
            }
            let r = self.row(i);
            (c.0 >= r[0] && c.0 <= r[0] + r[2] && c.1 >= r[1] && c.1 <= r[1] + r[3]).then(|| (i, widgets::zone(w, r, c.0)))
        })
    }
}

/// What a click landed on, in canvas coordinates, for context menus.
#[derive(Clone, Debug)]
pub enum Hit {
    Node(String),
    /// A widget row inside a node (node id, row index).
    Widget(String, usize),
    Group(usize),
    /// A native reroute dot (id).
    Reroute(i64),
    /// A wire: link index, the reroute ending the clicked segment (`None` = the target
    /// input), and the canvas point.
    Wire(usize, Option<i64>, (f64, f64)),
    Empty,
}

/// Wire between two nodes. `from_*` is the origin output, `to_*` the target input.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Link {
    pub from: usize,
    pub from_slot: usize,
    pub to: usize,
    pub to_slot: usize,
    /// Native reroute nearest the target ([`crate::workflow::Link::parent`]).
    pub parent: Option<i64>,
}

enum Drag {
    /// Moving the current selection; positions are captured at drag start.
    Nodes { idx: usize, grab: (f64, f64), start: Vec<(usize, (f64, f64))> },
    Pan { start_offset: (f64, f64) },
    /// Pressed on the minimap: the view follows the pointer.
    Mini,
    Link(LinkDrag),
    /// Moving a native reroute; `grab` is the pointer offset, `start` the position at press.
    Reroute { id: i64, grab: (f64, f64), start: (f64, f64), created: bool },
    /// Rubber-band selection (ctrl + drag on empty canvas, as in litegraph).
    Band { start: (f64, f64), end: (f64, f64) },
    /// Dragging a group's title bar moves the group and the nodes it holds.
    Group { idx: usize, start: [f64; 4], nodes: Vec<(usize, (f64, f64))>, grab: (f64, f64) },
    /// Pressed on a widget row: a click activates it, a horizontal drag scrubs numbers.
    Widget { node: usize, w: usize, zone: Zone, base: Value, moved: bool },
    /// Bottom-right grip: `start` is the size at drag begin, `snap` rounds to the grid.
    Resize { idx: usize, start: (f64, f64), snap: bool },
    /// Group's bottom-right corner: `start` is the rect at drag begin.
    GroupResize { idx: usize, start: [f64; 4], snap: bool },
}

/// A wire being dragged, anchored at one end. The free end is on the opposite
/// side: anchored at an output → looking for an input; anchored at an input
/// (shift on a connected output, or pulling a wire off an input) → looking for
/// a new output. In both cases the old wire is deleted up front, so dropping on
/// nothing leaves it removed.
struct LinkDrag {
    /// Node + slot the wire hangs from.
    node: usize,
    slot: usize,
    /// `true` when the anchor is an output of `node`.
    out: bool,
    ty: String,
    /// Canvas-space cursor position.
    to: (f64, f64),
    /// Anything added or removed during this drag (a wire pulled off a socket
    /// counts, so dropping it on nothing leaves the connection deleted).
    changed: bool,
    /// Reroute the new wire leaves from (shift-drag off a reroute, or a wire pulled off
    /// an input keeps its route).
    parent: Option<i64>,
}

#[derive(Default)]
struct State {
    view: View,
    nodes: Vec<Node>,
    /// Paint order, back to front. Indices into `nodes`; links stay index-stable.
    order: Vec<usize>,
    links: Vec<Link>,
    groups: Vec<Group>,
    /// Native reroutes (link midpoints). Ones no wire passes through are not drawn and
    /// not saved.
    reroutes: Vec<crate::workflow::Reroute>,
    drag: Option<Drag>,
    pointer: (f64, f64),
    /// Socket in the pointer's crosshairs `(node, out, slot)`: drawn per `ComfyGNOME.SlotHover`.
    hover: Option<(usize, bool, usize)>,
    /// Resize corner under the pointer (is a group, index), painted brighter.
    hot: Option<(bool, usize)>,
    /// Selected node ids (survives re-scenes: ids are stable).
    sel: HashSet<String>,
    /// Group picked by its title bar (frontend group selection → group toolbox).
    sel_group: Option<usize>,
    /// Decoded previews by `/view` query; `None` while loading or when undecodable.
    images: HashMap<String, Option<gtk::cairo::ImageSurface>>,
    /// Multiline text widgets scrolled with the wheel: node id → widget key → canvas px.
    text_scroll: HashMap<String, HashMap<String, f64>>,
    /// Host node id currently executing (green outline).
    running: Option<String>,
    /// Host node id → error message from the last run (red badge, banner).
    errors: Vec<(String, String)>,
    /// Find-bar matches (yellow outline) and the one the bar is on (orange).
    hits: HashSet<String>,
    hit_cur: Option<String>,
    /// Snap node moves/resizes to `snap_grid` (`Comfy.SnapToGrid.GridSize`).
    snap_always: bool,
    snap_grid: f64,
    /// `Comfy.LinkRenderMode`: -1 hidden, 0 straight, 1 linear, 2 spline (litegraph values).
    link_mode: i32,
    /// Subgraph collapse waiting out the double-click interval (a double-click enters the
    /// subgraph instead of collapsing it).
    pending_collapse: Option<gtk::glib::SourceId>,
}

impl State {
    /// litegraph `computedDisabled`: the widget's input is wired, or it is the
    /// `control_after_generate` companion of a wired widget.
    fn widget_disabled(&self, ni: usize, wi: usize) -> bool {
        let Some(n) = self.nodes.get(ni) else { return false };
        let wired = |w: &Widget| w.input.is_some_and(|k| self.links.iter().any(|l| l.to == ni && l.to_slot == k));
        let Some(w) = n.widgets.get(wi) else { return false };
        wired(w) || (w.label == "control_after_generate" && wi > 0 && wired(&n.widgets[wi - 1]))
    }

    /// Wheel over a multiline text widget scrolls its text instead of zooming the
    /// canvas; with Ctrl it resizes the text instead. Returns whether the wheel was consumed.
    fn scroll_text(&mut self, dy: f64, ctrl: bool) -> bool {
        let c = self.view.to_canvas(self.pointer);
        let Some(&i) = self.order.iter().rev().find(|&&i| self.nodes[i].contains(c)) else { return false };
        let Some((wi, _)) = self.widget_hit(i, c) else { return false };
        let n = &self.nodes[i];
        let Some(w) = n.widgets.get(wi).filter(|w| w.multiline()) else { return false };
        if ctrl {
            // Huge smooth-scroll deltas step once per notch, so the size never jumps.
            widgets::bump_text_scale((-dy).clamp(-1.0, 1.0));
            return true;
        }
        let r = n.row(wi);
        let max = widgets::text_content_h(w.value.as_str().unwrap_or(""), r[2]) - r[3];
        if max <= 0.5 {
            return false;
        }
        let off = self.text_scroll.entry(n.id.clone()).or_default().entry(w.key.clone()).or_insert(0.0);
        let next = (*off + dy * 3.0 * widgets::line_h()).clamp(0.0, max);
        // At either end the wheel goes back to zooming instead of being swallowed.
        if (next - *off).abs() < 0.5 {
            return false;
        }
        *off = next;
        true
    }
}

/// litegraph `snapPoint`: round to the nearest multiple; `0` keeps the value.
fn snap_to(v: f64, grid: f64) -> f64 {
    if grid > 0.0 { grid * (v / grid).round() } else { v }
}

impl State {
    fn toggle_collapse(&mut self, id: &str) {
        if let Some(n) = self.nodes.iter_mut().find(|n| n.id == id && !n.reroute) {
            n.collapsed = !n.collapsed;
            n.relayout();
        }
    }

    /// Zoomed in far enough to draw node titles, sockets, widgets and grips. Below it they
    /// are not painted, so nothing of them may react to the pointer either.
    fn detail(&self) -> bool {
        self.view.zoom >= DETAIL_ZOOM
    }

    /// [`Node::widget_at`], but nothing while widgets are not drawn.
    fn widget_hit(&self, i: usize, c: (f64, f64)) -> Option<(usize, Zone)> {
        self.nodes[i].widget_at(c).filter(|_| self.detail())
    }

    /// Topmost socket within `r` canvas units of `p`.
    fn hit_slot(&self, p: (f64, f64), r: f64) -> Option<(usize, bool, usize)> {
        for &i in self.order.iter().rev() {
            let n = &self.nodes[i];
            // Subgraph in/out brackets keep their dots at any zoom; node sockets vanish.
            if n.io.is_none() && !self.detail() {
                continue;
            }
            for (out, slots) in [(true, &n.outputs), (false, &n.inputs)] {
                for (si, _) in slots.iter().enumerate() {
                    let (sx, sy) = n.slot_pos(out, si);
                    // A collapsed node's input socket sits under its collapse button: the button wins.
                    if n.collapsed && !out && p.0 > sx + 3.0 {
                        continue;
                    }
                    if (sx - p.0).hypot(sy - p.1) <= r {
                        return Some((i, out, si));
                    }
                }
            }
        }
        None
    }

    /// Topmost node whose resize triangle (16 screen px legs, inside the bottom corner) holds `p`.
    fn grip_node(&self, p: (f64, f64)) -> Option<usize> {
        let (g, left) = (grip(self.view.zoom), resize_left());
        if !self.detail() {
            return None;
        }
        self.order.iter().rev().copied().find(|&i| {
            let n = &self.nodes[i];
            let cx = if left { n.pos.0 } else { n.pos.0 + n.size.0 };
            let (u, v) = (if left { p.0 - cx } else { cx - p.0 }, n.pos.1 + n.body_h() - p.1);
            !n.flat() && n.io.is_none() && u >= -2.0 / self.view.zoom && v >= -2.0 / self.view.zoom && u + v <= g
        })
    }

    /// System cursor name for canvas point `c`: diagonal arrows over a resize corner, a cross
    /// over a socket (same hit tests as the press handler); `None` = default arrow.
    fn cursor_at(&self, c: (f64, f64)) -> Option<&'static str> {
        let resize = if resize_left() { "nesw-resize" } else { "nwse-resize" };
        match self.drag {
            Some(Drag::Resize { .. } | Drag::GroupResize { .. }) => return Some(resize),
            Some(Drag::Link(_)) => return Some("crosshair"),
            Some(_) => return None,
            None => {}
        }
        let z = self.view.zoom;
        if self.grip_node(c).is_some() && self.hit_slot(c, 5.0 / z).is_none() {
            return Some(resize);
        }
        if self.hit_slot(c, 9.0 / z).is_some() {
            return Some("crosshair");
        }
        if self.nodes.iter().any(|n| n.contains(c)) {
            return None;
        }
        let hs = grip(z);
        let corner = self.groups.iter().any(|g| {
            let (rx, ry) = (if resize_left() { g.rect[0] } else { g.rect[0] + g.rect[2] }, g.rect[1] + g.rect[3]);
            let u = if resize_left() { c.0 - rx } else { rx - c.0 };
            u >= 0.0 && c.1 <= ry && u + (ry - c.1) < hs
        });
        corner.then_some(resize)
    }

    /// Everything node `i` paints, outlines and badges included.
    fn node_rect(&self, i: usize) -> [f64; 4] {
        let n = &self.nodes[i];
        let m = 12.0 + 6.0 / self.view.zoom;
        [n.pos.0 - m, n.pos.1 - TITLE_H - m, n.size.0 + 2.0 * m, n.body_h() + TITLE_H + 2.0 * m]
    }

    /// Canvas rects painted by nodes `ids` and the wires on them (for [`Shared::damage`]).
    fn reach(&self, ids: &[usize]) -> Vec<[f64; 4]> {
        let mut out: Vec<[f64; 4]> = ids.iter().filter(|i| **i < self.nodes.len()).map(|&i| self.node_rect(i)).collect();
        let on: HashSet<usize> = ids.iter().copied().collect();
        for l in self.links.iter().filter(|l| on.contains(&l.from) || on.contains(&l.to)) {
            let Some((pts, _)) = self.wire(l) else { continue };
            for w in pts.windows(2) {
                // Along the curve, not its bounding box: a long diagonal wire touches few tiles.
                for q in wire_points(self.link_mode, w[0], w[1]).windows(2) {
                    let (x, y) = (q[0].0.min(q[1].0), q[0].1.min(q[1].1));
                    out.push([x - 12.0, y - 12.0, (q[0].0 - q[1].0).abs() + 24.0, (q[0].1 - q[1].1).abs() + 24.0]);
                }
            }
        }
        out
    }

    /// Resize corner the pointer is on: it lights up. (is a group, index)
    fn hot_grip(&self) -> Option<(bool, usize)> {
        let p = self.view.to_canvas(self.pointer);
        if let Some(i) = self.grip_node(p) {
            return Some((false, i));
        }
        let gl = grip(self.view.zoom);
        self.groups.iter().rposition(|g| {
            let u = if resize_left() { p.0 - g.rect[0] } else { g.rect[0] + g.rect[2] - p.0 };
            let v = g.rect[1] + g.rect[3] - p.1;
            u >= 0.0 && v >= 0.0 && u + v < gl
        }).map(|i| (true, i))
    }

    /// Rect to repaint when `hot` lights up or goes out.
    fn grip_rect(&self, hot: (bool, usize)) -> Option<[f64; 4]> {
        let (left, m) = (resize_left(), grip(self.view.zoom) + 2.0);
        let (x, y, w) = if hot.0 {
            let g = self.groups.get(hot.1)?;
            (g.rect[0], g.rect[1] + g.rect[3], g.rect[2])
        } else {
            let n = self.nodes.get(hot.1)?;
            (n.pos.0, n.pos.1 + n.body_h(), n.size.0)
        };
        Some([if left { x } else { x + w } - m, y - m, 2.0 * m, 2.0 * m])
    }

    /// Subgraph brackets: they react to the pointer anywhere on them.
    fn io_rects(&self) -> Vec<[f64; 4]> {
        (0..self.nodes.len()).filter(|&i| self.nodes[i].io.is_some()).map(|i| self.node_rect(i)).collect()
    }

    fn sig(&self) -> Sig {
        Sig {
            sel: self.sel.clone(),
            group: self.sel_group,
            top: self.order.last().copied(),
            rest: [self.links.len(), self.errors.len(), self.reroutes.len(), self.nodes.iter().filter(|n| n.collapsed).count()],
        }
    }

    /// Node whose picture is under `c`, and its `/view` key: what a press there would drag out.
    /// Live sampler frames have no file behind them.
    fn picture_at(&self, c: (f64, f64)) -> Option<(usize, String)> {
        if !IMAGE_DRAG.with(Cell::get) || !self.detail() {
            return None;
        }
        let i = self.hit_node(c)?;
        let n = &self.nodes[i];
        let (r, key) = (n.img_rect?, n.images.first()?);
        let (x, y) = (c.0 - n.pos.0, c.1 - n.pos.1);
        let on = x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3];
        let loaded = matches!(self.images.get(key), Some(Some(_)));
        (on && loaded && key.starts_with("filename=") && self.grip_node(c).is_none() && self.widget_hit(i, c).is_none()).then(|| (i, key.clone()))
    }

    /// Topmost node under canvas point `p`.
    fn hit_node(&self, p: (f64, f64)) -> Option<usize> {
        self.order.iter().rev().copied().find(|&i| self.nodes[i].contains(p))
    }

    /// Group whose title bar covers `p` (kept grabbable at low zoom).
    fn hit_group(&self, p: (f64, f64)) -> Option<usize> {
        let hh = 34.0f64.max(26.0 / self.view.zoom);
        self.groups.iter().rposition(|g| {
            let r = g.rect;
            p.0 >= r[0] && p.0 <= r[0] + r[2] && p.1 >= r[1] && p.1 <= r[1] + hh
        })
    }

    /// Group whose whole rect covers `p` (context menu target).
    fn group_at(&self, p: (f64, f64)) -> Option<usize> {
        self.groups.iter().rposition(|g| {
            let r = g.rect;
            p.0 >= r[0] && p.0 <= r[0] + r[2] && p.1 >= r[1] && p.1 <= r[1] + r[3]
        })
    }

    /// Reroute positions a wire passes, origin side first.
    fn route(&self, l: &Link) -> Vec<(i64, (f64, f64))> {
        let mut ids = crate::workflow::reroute_chain(&self.reroutes, l.parent);
        ids.reverse();
        ids.into_iter().filter_map(|id| Some((id, self.reroutes.iter().find(|r| r.id == id)?.pos))).collect()
    }

    /// Wire geometry: socket, reroutes…, socket.
    fn wire(&self, l: &Link) -> Option<(Vec<(f64, f64)>, Vec<i64>)> {
        let (a, b) = (self.nodes.get(l.from)?, self.nodes.get(l.to)?);
        let r = self.route(l);
        let mut pts = vec![a.slot_pos(true, l.from_slot)];
        pts.extend(r.iter().map(|x| x.1));
        pts.push(b.slot_pos(false, l.to_slot));
        Some((pts, r.into_iter().map(|x| x.0).collect()))
    }

    /// Reroute dot under `p` (only ones a wire passes through).
    fn hit_reroute(&self, p: (f64, f64)) -> Option<i64> {
        let used: HashSet<i64> = self.links.iter().flat_map(|l| crate::workflow::reroute_chain(&self.reroutes, l.parent)).collect();
        self.reroutes.iter().rev().find(|r| used.contains(&r.id) && (r.pos.0 - p.0).hypot(r.pos.1 - p.1) <= REROUTE_R).map(|r| r.id)
    }

    /// Wire segment under `p`: link index and the reroute ending that segment (`None`:
    /// the segment into the target input).
    fn hit_wire(&self, p: (f64, f64), tol: f64) -> Option<(usize, Option<i64>)> {
        for (li, l) in self.links.iter().enumerate().rev() {
            let Some((pts, ids)) = self.wire(l) else { continue };
            for (k, w) in pts.windows(2).enumerate() {
                let poly = wire_points(self.link_mode, w[0], w[1]);
                if poly.windows(2).any(|q| seg_dist(p, q[0], q[1]) <= tol) {
                    return Some((li, ids.get(k).copied()));
                }
            }
        }
        None
    }

    /// litegraph `createReroute`: a new reroute in front of `before` (a reroute, or the
    /// link's own last segment), spliced into every chain running through that segment.
    fn split_wire(&mut self, li: usize, before: Option<i64>, pos: (f64, f64)) -> Option<i64> {
        let l = *self.links.get(li)?;
        let bp = match before {
            Some(b) => self.reroutes.iter().find(|r| r.id == b)?.parent,
            None => l.parent,
        };
        let id = self.reroutes.iter().map(|r| r.id).max().unwrap_or(0) + 1;
        let chains: Vec<(usize, Vec<i64>)> = match before {
            Some(b) => self
                .links
                .iter()
                .enumerate()
                .map(|(i, x)| (i, crate::workflow::reroute_chain(&self.reroutes, x.parent)))
                .filter(|(_, c)| c.contains(&b))
                .collect(),
            None => vec![(li, crate::workflow::reroute_chain(&self.reroutes, l.parent))],
        };
        for (i, chain) in chains {
            if self.links[i].parent == bp {
                self.links[i].parent = Some(id);
            }
            for r in self.reroutes.iter_mut().filter(|r| chain.contains(&r.id) && r.parent == bp) {
                r.parent = Some(id);
            }
        }
        self.reroutes.push(crate::workflow::Reroute { id, parent: bp, pos, raw: Value::Null });
        Some(id)
    }

    /// litegraph `removeReroute`: whatever hung off it now hangs off its parent.
    fn remove_reroute(&mut self, id: i64) {
        let Some(at) = self.reroutes.iter().position(|r| r.id == id) else { return };
        let parent = self.reroutes.remove(at).parent;
        for r in self.reroutes.iter_mut().filter(|r| r.parent == Some(id)) {
            r.parent = parent;
        }
        for l in self.links.iter_mut().filter(|l| l.parent == Some(id)) {
            l.parent = parent;
        }
    }

    /// Topmost socket on the `out` side that the dragged wire may land on.
    fn hit_target(&self, p: (f64, f64), r: f64, ty: &str, out: bool) -> Option<(usize, usize)> {
        for &i in self.order.iter().rev() {
            let n = &self.nodes[i];
            let slots = if out { &n.outputs } else { &n.inputs };
            for (si, slot) in slots.iter().enumerate() {
                let (sx, sy) = n.slot_pos(out, si);
                if (sx - p.0).hypot(sy - p.1) > r {
                    continue;
                }
                // `ty` is the free end's type: the anchor decides which side is compared.
                let ok = if out { compatible(&slot.ty, ty) } else { compatible(ty, &slot.ty) };
                if ok || slot.ty.is_empty() || ty.is_empty() {
                    return Some((i, si));
                }
            }
        }
        None
    }

    /// Drop the dragged wire on the opposite side. Inputs take one link only
    /// (replacing what was there); outputs fan out freely.
    fn finish_link(&mut self, d: &mut LinkDrag, r: f64) -> bool {
        let Some((other, slot)) = self.hit_target(d.to, r, &d.ty, !d.out) else { return false };
        if d.out {
            self.links.retain(|l| !(l.to == other && l.to_slot == slot));
            self.links.push(Link { from: d.node, from_slot: d.slot, to: other, to_slot: slot, parent: d.parent });
        } else {
            self.links.push(Link { from: other, from_slot: slot, to: d.node, to_slot: d.slot, parent: None });
        }
        d.changed = true;
        true
    }
}

/// What a press can change in the scene, compared before and after it.
#[derive(PartialEq)]
struct Sig {
    sel: HashSet<String>,
    group: Option<usize>,
    top: Option<usize>,
    /// Counts of wires, errors, reroutes, collapsed nodes.
    rest: [usize; 4],
}

impl Shared {
    /// Repaint what differs from `was` (mostly: the nodes that were or are selected).
    fn settle(&self, was: Sig) {
        let s = self.borrow();
        let now = s.sig();
        if was == now {
            return;
        }
        if was.rest != now.rest {
            drop(s);
            return self.touch();
        }
        let mut ids: Vec<usize> = (0..s.nodes.len()).filter(|&i| was.sel.contains(&s.nodes[i].id) != now.sel.contains(&s.nodes[i].id)).collect();
        if was.top != now.top {
            ids.extend(now.top); // raised above its neighbours
        }
        let mut d = s.reach(&ids);
        for g in [was.group, now.group].into_iter().flatten().filter(|_| was.group != now.group) {
            if let Some(g) = s.groups.get(g) {
                d.push([g.rect[0] - 4.0, g.rect[1] - 4.0, g.rect[2] + 8.0, g.rect[3] + 8.0]);
            }
        }
        drop(s);
        self.damage(d);
    }
}

/// Socket types match when identical, when either side is a wildcard, or when the
/// input lists alternatives (`"IMAGE,MASK"`).
pub fn compatible(out_ty: &str, in_ty: &str) -> bool {
    let ok = |t: &str| t == out_ty || t == "*" || out_ty.is_empty() || out_ty == "*";
    in_ty.is_empty() || in_ty.split(',').any(|t| ok(t.trim()))
}

/// Socket colour of a type in the live palette (`crate::theme`), the link colour for unlisted types.
pub fn type_color(ty: &str) -> u32 {
    crate::theme::current().slot(ty)
}

type WidgetCb = Box<dyn Fn(&str, &str, Value, bool)>;

/// A picture scaled down for the canvas: plain bytes, so a worker thread can make it. Decoding
/// full-size renders on the UI thread froze it for every picture of a tab being opened.
pub struct Preview {
    w: i32,
    h: i32,
    data: Vec<u8>,
}

impl Preview {
    /// Decode `bytes`, at most 512 px a side. Slow: call it from a worker.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        use gtk::cairo::{Context, Filter, Format, ImageSurface};
        let tex = gdk::Texture::from_bytes(&gtk::glib::Bytes::from(bytes)).ok()?;
        let (w, h) = (tex.width(), tex.height());
        if w < 1 || h < 1 {
            return None;
        }
        let stride = w as usize * 4;
        let mut data = vec![0u8; stride * h as usize];
        tex.download(&mut data, stride);
        drop(tex);
        let k = (512.0 / w.max(h) as f64).min(1.0);
        if k >= 1.0 {
            return Some(Self { w, h, data });
        }
        let full = ImageSurface::create_for_data(data, Format::ARgb32, w, h, stride as i32).ok()?;
        let (tw, th) = (((w as f64 * k).round() as i32).max(1), ((h as f64 * k).round() as i32).max(1));
        let mut small = ImageSurface::create(Format::ARgb32, tw, th).ok()?;
        {
            let cr = Context::new(&small).ok()?;
            cr.scale(k, k);
            cr.set_source_surface(&full, 0.0, 0.0).ok()?;
            cr.source().set_filter(Filter::Best);
            cr.paint().ok()?;
        }
        let data = small.data().ok()?.to_vec(); // ARGB32 rows are exactly 4 bytes per pixel
        Some(Self { w: tw, h: th, data })
    }
}

#[derive(Clone)]
pub struct Canvas {
    pub area: gtk::DrawingArea,
    state: Rc<Shared>,
    on_activate: Rc<RefCell<Option<Box<dyn Fn(&str, (f64, f64))>>>>,
    on_change: Rc<RefCell<Option<Box<dyn Fn()>>>>,
    on_context: Rc<RefCell<Option<Box<dyn Fn(f64, f64, Hit)>>>>,
    /// (node id, widget key, new value, structural)
    on_widget: Rc<RefCell<Option<WidgetCb>>>,
    /// A wire was dropped on empty canvas: (source node, slot, from output?, type, drop pos).
    on_link_menu: Rc<RefCell<Option<Box<dyn Fn(&str, usize, bool, &str, (f64, f64))>>>>,
    /// Title double-clicked and edited in place: (node id, new title).
    on_rename: Rc<RefCell<Option<Box<dyn Fn(&str, String)>>>>,
    on_group_rename: Rc<RefCell<Option<Box<dyn Fn(usize, String)>>>>,
    /// A graph was set before the widget had a size: fit as soon as it does.
    pending_fit: Rc<Cell<bool>>,
    /// REST base for prompt autocomplete (set by the workspace once connected).
    api_base: Rc<RefCell<Option<String>>>,
}

impl Canvas {
    pub fn new() -> Self {
        let state: Rc<Shared> = Rc::default();
        let c = Self {
            area: tiles::Area::new(&state).upcast(),
            state,
            on_activate: Rc::default(),
            on_change: Rc::default(),
            on_context: Rc::default(),
            on_widget: Rc::default(),
            on_link_menu: Rc::default(),
            on_rename: Rc::default(),
            on_group_rename: Rc::default(),
            pending_fit: Rc::default(),
            api_base: Rc::default(),
        };
        let me = c.clone();
        let pending = c.pending_fit.clone();
        c.state.borrow_mut().link_mode = 2; // litegraph's default: spline
        c.area.connect_resize(move |_, w, h| {
            if pending.get() && w > 10 && h > 10 {
                me.fit_view();
            }
        });
        c.setup_input();
        c
    }

    /// Replace the whole scene and fit it into view.
    pub fn set_graph(&self, nodes: Vec<Node>, links: Vec<Link>, groups: Vec<Group>) {
        let mut s = self.state.borrow_mut();
        // Keep the stacking order across re-renders (a LoRA strength click re-renders the scene):
        // resetting it to file order dropped the node you were using behind its neighbours,
        // which then hid its DOM widgets and swallowed clicks until it was raised again.
        let rank: HashMap<&str, usize> = s.order.iter().enumerate().map(|(k, &i)| (s.nodes[i].id.as_str(), k)).collect();
        let mut order: Vec<usize> = (0..nodes.len()).collect();
        order.sort_by_key(|&i| rank.get(nodes[i].id.as_str()).copied().unwrap_or(usize::MAX));
        drop(rank);
        s.order = order;
        let mut nodes = nodes;
        nodes.iter_mut().for_each(Node::relayout);
        s.nodes = nodes;
        s.links = links;
        s.groups = groups;
        
        s.drag = None;
        // Widgets are rebuilt per scene: keep scroll only for widgets that still exist.
        let State { nodes, text_scroll, .. } = &mut *s;
        text_scroll.retain(|id, m| {
            let Some(n) = nodes.iter().find(|n| &n.id == id) else { return false };
            m.retain(|k, _| n.widgets.iter().any(|w| &w.key == k));
            !m.is_empty()
        });
        drop(s);
        self.pending_fit.set(true);
        self.fit_view();
    }

    /// Native reroutes of the shown graph (set after [`Self::set_graph`]).
    pub fn set_reroutes(&self, r: Vec<crate::workflow::Reroute>) {
        self.state.borrow_mut().reroutes = r;
        self.area.queue_draw();
    }

    pub fn reroutes(&self) -> Vec<crate::workflow::Reroute> {
        self.state.borrow().reroutes.clone()
    }

    fn edit_routes(&self, f: impl FnOnce(&mut State)) {
        f(&mut self.state.borrow_mut());
        self.area.queue_draw();
        if let Some(cb) = self.on_change.borrow().as_ref() {
            cb();
        }
    }

    /// Context menu: "Delete Reroute".
    pub fn remove_reroute(&self, id: i64) {
        self.edit_routes(|s| s.remove_reroute(id));
    }

    /// Context menu: "Add Reroute" on a wire segment ([`Hit::Wire`]).
    pub fn add_reroute(&self, li: usize, before: Option<i64>, pos: (f64, f64)) {
        self.edit_routes(|s| {
            s.split_wire(li, before, pos);
        });
    }

    /// Context menu: "Delete Link".
    pub fn remove_link(&self, li: usize) {
        self.edit_routes(|s| {
            if li < s.links.len() {
                s.links.remove(li);
            }
        });
    }

    /// Copy of the current scene (nodes carry live positions).
    pub fn scene(&self) -> (Vec<Node>, Vec<Link>, Vec<Group>) {
        let s = self.state.borrow();
        (s.nodes.clone(), s.links.clone(), s.groups.clone())
    }

    pub fn view(&self) -> (f64, (f64, f64)) {
        let v = self.state.borrow().view;
        (v.zoom, v.offset)
    }

    /// Restore an explicit viewport (wins over the initial auto-fit).
    pub fn set_view(&self, zoom: f64, offset: (f64, f64)) {
        self.pending_fit.set(false);
        let mut s = self.state.quiet();
        s.view = View { zoom: zoom.clamp(transform::ZOOM_MIN, transform::ZOOM_MAX), offset };
        drop(s);
        self.area.queue_draw();
    }

    /// Double-click on a node (by id).
    /// Double-click: node id (subgraph drill-in) or "" on empty space; second arg is the canvas position.
    pub fn connect_activate(&self, f: impl Fn(&str, (f64, f64)) + 'static) {
        *self.on_activate.borrow_mut() = Some(Box::new(f));
    }

    /// Double-click on a node's title text: rename it in place (Enter saves, clicking off cancels).
    pub fn connect_group_rename(&self, f: impl Fn(usize, String) + 'static) {
        *self.on_group_rename.borrow_mut() = Some(Box::new(f));
    }

    pub fn connect_rename(&self, f: impl Fn(&str, String) + 'static) {
        *self.on_rename.borrow_mut() = Some(Box::new(f));
    }

    /// A node moved or a wire was connected/disconnected (edits to persist).
    /// `always` = `pysssss.SnapToGrid`; `grid` = `Comfy.SnapToGrid.GridSize` (0 = keep).
    pub fn set_snap(&self, always: bool, grid: f64) {
        let mut s = self.state.borrow_mut();
        s.snap_always = always;
        s.snap_grid = grid;
    }

    /// `Comfy.LinkRenderMode` (litegraph: -1 hidden, 0 straight, 1 linear, 2 spline).
    pub fn set_link_mode(&self, mode: i32) {
        self.state.borrow_mut().link_mode = mode;
        self.area.queue_draw();
    }

    /// Right-click menu entries for widget row `idx` of node `id`, derived from the widget
    /// kind (see `widgets::menu`), so every node's rows get their own actions for free.
    pub fn widget_menu(&self, id: &str, idx: usize) -> Vec<(String, widgets::Action, bool)> {
        let s = self.state.borrow();
        let Some(n) = s.nodes.iter().find(|n| n.id == id) else { return Vec::new() };
        widgets::menu(&n.widgets, idx)
    }

    /// Widget row `idx` of node `id` (label, model key, current value).
    pub fn widget_at_id(&self, id: &str, idx: usize) -> Option<(String, String, Value)> {
        let s = self.state.borrow();
        let n = s.nodes.iter().find(|n| n.id == id)?;
        let w = n.widgets.get(idx)?;
        Some((w.label.clone(), w.key.clone(), w.value.clone()))
    }

    pub fn connect_change(&self, f: impl Fn() + 'static) {
        *self.on_change.borrow_mut() = Some(Box::new(f));
    }

    /// Right click on the canvas: what sits under the pointer.
    pub fn connect_context(&self, f: impl Fn(f64, f64, Hit) + 'static) {
        *self.on_context.borrow_mut() = Some(Box::new(f));
    }

    /// A widget value was edited (or a button pressed: value `Null`).
    pub fn connect_widget(&self, f: impl Fn(&str, &str, Value, bool) + 'static) {
        *self.on_widget.borrow_mut() = Some(Box::new(f));
    }

    /// A wire was dropped on empty canvas: offer nodes that can accept it there.
    pub fn connect_link_menu(&self, f: impl Fn(&str, usize, bool, &str, (f64, f64)) + 'static) {
        *self.on_link_menu.borrow_mut() = Some(Box::new(f));
    }

    /// Backend base URL used by prompt autocomplete. Set after connecting.
    pub fn set_api_base(&self, base: &str) {
        *self.api_base.borrow_mut() = Some(base.to_owned());
    }

    /// Image keys wanted by nodes that are neither loaded nor loading; marks them loading.
    pub fn missing_images(&self) -> Vec<String> {
        let mut s = self.state.borrow_mut();
        let want: Vec<String> = s.nodes.iter().flat_map(|n| n.images.first().cloned().into_iter().chain(n.overlay.iter().filter_map(|o| o.mask.clone())).chain(n.widgets.iter().flat_map(widgets::cloud_images))).collect();
        // Previews no node shows any more were kept for the whole session (~1 MB each): drop them.
        s.images.retain(|k, _| want.contains(k));
        let mut out = Vec::new();
        for k in want {
            if !s.images.contains_key(&k) {
                s.images.insert(k.clone(), None);
                out.push(k);
            }
        }
        out
    }

    /// Show a decoded picture ([`Preview::decode`]) wherever `key` is wanted.
    pub fn put_image(&self, key: &str, p: Preview) {
        let Ok(surf) = gtk::cairo::ImageSurface::create_for_data(p.data, gtk::cairo::Format::ARgb32, p.w, p.h, p.w * 4) else { return };
        let mut s = self.state.quiet();
        s.images.insert(key.to_owned(), Some(surf));
        let k = key.to_owned();
        let on: Vec<[f64; 4]> = (0..s.nodes.len())
            .filter(|&i| {
                let n = &s.nodes[i];
                n.images.first() == Some(&k) || n.overlay.as_ref().is_some_and(|o| o.mask.as_ref() == Some(&k)) || n.widgets.iter().any(|w| matches!(w.kind, WKind::Cloud(..)))
            })
            .map(|i| s.node_rect(i))
            .collect();
        drop(s);
        self.state.damage(on);
        self.area.queue_draw();
    }

    /// Drop a cached preview so the next `missing_images` fetches it again (file overwritten).
    pub fn forget_image(&self, key: &str) {
        self.state.borrow_mut().images.remove(key);
    }

    /// First picture shown on node `id` (a `/view` query key).
    pub fn node_image(&self, id: &str) -> Option<String> {
        self.state.borrow().nodes.iter().find(|n| n.id == id)?.images.first().cloned()
    }

    /// Show `keys` on node `id`.
    pub fn set_node_images(&self, id: &str, keys: Vec<String>) {
        let mut s = self.state.quiet();
        let Some(i) = s.nodes.iter().position(|n| n.id == id) else { return };
        let mut d = s.reach(&[i]);
        s.nodes[i].images = keys;
        s.nodes[i].relayout();
        d.extend(s.reach(&[i]));
        drop(s);
        self.state.damage(d);
        self.area.queue_draw();
    }

    /// Picture under screen point `(x, y)`: node id, `/view` key and a thumbnail.
    pub fn picture_at(&self, x: f64, y: f64) -> Option<(String, String, Option<gdk::Texture>)> {
        let s = self.state.borrow();
        let (i, key) = s.picture_at(s.view.to_canvas((x, y)))?;
        // The press decided this is no node move (`Drag`), wire or modifier gesture.
        if s.drag.is_some() {
            return None;
        }
        let thumb = s.images.get(&key).and_then(Option::as_ref).and_then(|p| tiles::thumbnail(p, 192.0));
        Some((s.nodes[i].id.clone(), key, thumb))
    }

    pub fn same(&self, o: &Canvas) -> bool {
        Rc::ptr_eq(&self.state, &o.state)
    }

    pub fn set_hits(&self, hits: HashSet<String>, cur: Option<String>) {
        let mut s = self.state.borrow_mut();
        s.hits = hits;
        s.hit_cur = cur;
        drop(s);
        self.area.queue_draw();
    }

    pub fn set_errors(&self, errors: Vec<(String, String)>) {
        self.state.borrow_mut().errors = errors;
        self.area.queue_draw();
    }

    pub fn set_running(&self, id: Option<String>) {
        let mut s = self.state.quiet();
        if s.running == id {
            return;
        }
        let was = std::mem::replace(&mut s.running, id);
        let d = (0..s.nodes.len()).filter(|&i| [&was, &s.running].into_iter().flatten().any(|r| *r == s.nodes[i].id)).map(|i| s.node_rect(i)).collect();
        drop(s);
        self.state.damage(d);
        self.area.queue_draw();
    }

    fn emit(&self, id: &str, key: &str, value: Value, store: bool) {
        let structural = {
            let mut s = self.state.borrow_mut();
            let Some(w) = s.nodes.iter_mut().find(|n| n.id == id).and_then(|n| n.widgets.iter_mut().find(|w| w.key == key)) else { return };
            if store {
                w.value = value.clone();
            }
            w.structural
        };
        self.area.queue_draw();
        if let Some(f) = self.on_widget.borrow().as_ref() {
            f(id, key, value, structural);
        }
    }

    /// Click on a widget row: step, toggle, or open the matching editor.
    fn activate_widget(&self, ni: usize, wi: usize, zone: Zone) {
        use widgets::{as_num, edit_combo, edit_number, edit_text, lora_with, num_value, step_of};
        let (id, w, rect, linked, ptr, rw) = {
            let s = self.state.borrow();
            let Some(n) = s.nodes.get(ni) else { return };
            let Some(w) = n.widgets.get(wi).cloned() else { return };
            let r = n.row(wi);
            let (a, b) = (s.view.to_screen((r[0], r[1])), s.view.to_screen((r[0] + r[2], r[1] + r[3])));
            let rect = [a.0 as i32, a.1 as i32, (b.0 - a.0) as i32, (b.1 - a.1) as i32];
            let linked = s.widget_disabled(ni, wi);
            let c = s.view.to_canvas(s.pointer);
            (n.id.clone(), w, rect, linked, (c.0 - r[0], c.1 - r[1]), r[2])
        };
        if linked {
            return;
        }
        let dir = match zone { Zone::Dec => -1.0, Zone::Inc => 1.0, _ => 0.0 };
        let key = w.key.clone();
        let btn_id = id.clone();
        let me = self.clone();
        let send = move |v: Value| me.emit(&id, &key, v, true);
        match (&w.kind, zone) {
            (WKind::Int { .. } | WKind::Float { .. }, Zone::Dec | Zone::Inc) => {
                send(num_value(&w.kind, as_num(&w.value) + dir * step_of(&w.kind)));
            }
            (WKind::Int { min, max, step }, _) => {
                edit_number(&self.area, rect, as_num(&w.value), *min, *max, *step, 0, move |x| send(Value::from(x.round() as i64)));
            }
            (WKind::Float { min, max, step, prec }, _) => {
                let k = w.kind.clone();
                edit_number(&self.area, rect, as_num(&w.value), *min, *max, *step, *prec as u32, move |x| send(num_value(&k, x)));
            }
            (WKind::Combo(opts), Zone::Dec | Zone::Inc) => {
                let cur = opts.iter().position(|o| Some(o.as_str()) == w.value.as_str()).unwrap_or(0) as i64;
                if let Some(o) = opts.get((cur + dir as i64).clamp(0, opts.len() as i64 - 1) as usize) {
                    send(Value::from(o.clone()));
                }
            }
            (WKind::Combo(opts), _) => {
                edit_combo(&self.area, rect, opts, w.value.as_str().unwrap_or(""), None, move |c| {
                    if let Some(c) = c {
                        send(Value::from(c));
                    }
                });
            }
            (WKind::Bool, _) => send(Value::Bool(!w.value.as_bool().unwrap_or(false))),
            (WKind::Text { multiline }, _) => {
                let completion = self.api_base.borrow().clone().map(|base| widgets::TextCompletion { base });
                if *multiline && widgets::inline_text() {
                    // Follow the row as the view pans/zooms; None once the node is gone or collapsed.
                    let (st, nid) = (Rc::downgrade(&self.state), btn_id.clone());
                    let place: widgets::PlaceFn = Rc::new(move || {
                        let st = st.upgrade()?;
                        let s = st.borrow();
                        let n = s.nodes.iter().find(|n| n.id == nid).filter(|n| !n.collapsed)?;
                        let r = n.row(wi);
                        let (a, b) = (s.view.to_screen((r[0], r[1])), s.view.to_screen((r[0] + r[2], r[1] + r[3])));
                        Some(([a.0, a.1, b.0 - a.0, b.1 - a.1], s.view.zoom))
                    });
                    let send2 = send.clone();
                    if widgets::edit_text_inline(&self.area, place, w.value.as_str().unwrap_or(""), completion.clone(), move |t| send2(Value::from(t))) {
                        return;
                    }
                }
                edit_text(&self.area, rect, w.value.as_str().unwrap_or(""), *multiline, completion, move |t| send(Value::from(t)));
            }
            (WKind::Button, _) => self.emit(&btn_id, &w.key, Value::Null, false),
            (WKind::Lora(_), Zone::Toggle) => send(lora_with(&w.value, "on", Value::Bool(!w.value["on"].as_bool().unwrap_or(true)))),
            (WKind::Lora(_), Zone::Dec | Zone::Inc) => {
                let v = ((as_num(&w.value["strength"]) + dir * 0.05) * 100.0).round() / 100.0;
                send(lora_with(&w.value, "strength", Value::from(v)));
            }
            (WKind::Lora(_), Zone::Aux) => {
                let old = w.value.clone();
                edit_number(&self.area, rect, as_num(&w.value["strength"]), -100.0, 100.0, 0.05, 2, move |x| {
                    send(lora_with(&old, "strength", Value::from((x * 100.0).round() / 100.0)))
                });
            }
            (WKind::Lora(opts), _) => {
                let old = w.value.clone();
                edit_combo(&self.area, rect, opts, w.value["lora"].as_str().unwrap_or(""), Some("✕ Remove this LoRA"), move |c| {
                    send(match c {
                        Some(name) => lora_with(&old, "lora", Value::from(name)),
                        None => Value::Null,
                    })
                });
            }
            (WKind::Cloud(mode), _) => self.activate_cloud(&w, *mode, widgets::cloud_hit(&w, rw, ptr), rect, ptr),
            (WKind::Seed, Zone::Inc) => {
                // 🎲: roll now, remember it — the queued copies then reuse it as Fixed would.
                let mut st = crate::dasiwa::SeedState::parse(w.value.as_str().unwrap_or(""));
                st.last_seed = Some(crate::dasiwa::rand_seed().to_string());
                st.recent.truncate(9);
                st.recent.insert(0, st.last_seed.clone().unwrap_or_default());
                send(Value::from(st.to_json()));
            }
            (WKind::Seed, _) => {
                let mut st = crate::dasiwa::SeedState::parse(w.value.as_str().unwrap_or(""));
                st.mode = if st.mode == "fixed" { "random".into() } else { "fixed".into() };
                send(Value::from(st.to_json()));
            }
            _ => {}
        }
    }

    /// Click inside an EreNodes tag widget.
    fn activate_cloud(&self, w: &Widget, mode: widgets::CloudMode, hit: widgets::CHit, rect: [i32; 4], ptr: (f64, f64)) {
        use crate::erenodes as ere;
        use widgets::CHit;
        let tags = w.value.as_array().cloned().unwrap_or_default();
        let (id, key) = (self.node_of_widget(w), w.key.clone());
        let me = self.clone();
        let send = move |v: Value| me.emit(&id, &key, v, true);
        let (id2, key2, me2) = (self.node_of_widget(w), w.key.clone(), self.clone());
        let op = move |o: Value| me2.emit(&id2, &key2, o, false);
        // Popup anchored at the click, not the whole (possibly huge) row.
        let at = [rect[0] + ptr.0 as i32, rect[1] + ptr.1 as i32 - 6, 1, 12];
        match hit {
            CHit::Tag(i) => {
                let mut t = tags;
                if let Some(x) = t.get_mut(i) {
                    x["active"] = Value::Bool(!ere::active(x));
                }
                send(Value::Array(t));
            }
            CHit::Menu => {
                let mut opts: Vec<String> = ["Toggle All Tags", "Remove All Tags", "Remove Inactive Tags", "Load Tag Group…"].map(String::from).into();
                opts.extend(ere::CONVERT.iter().map(|(d, _)| format!("Convert to {d}")));
                widgets::edit_combo(&self.area, at, &opts, "", None, move |c| {
                    let Some(c) = c else { return };
                    let any_off = tags.iter().any(|t| !ere::active(t));
                    match c.as_str() {
                        "Toggle All Tags" => send(Value::Array(tags.iter().cloned().map(|mut t| { t["active"] = Value::Bool(any_off); t }).collect())),
                        "Remove All Tags" => send(Value::Array(vec![])),
                        "Remove Inactive Tags" => send(Value::Array(tags.iter().filter(|t| ere::active(t)).cloned().collect())),
                        "Load Tag Group…" => op(serde_json::json!({"op": "load", "at": at})),
                        c => {
                            if let Some((_, ty)) = ere::CONVERT.iter().find(|(d, _)| format!("Convert to {d}") == c) {
                                op(serde_json::json!({"op": "convert", "type": ty}));
                            }
                        }
                    }
                });
            }
            CHit::Add => op(serde_json::json!({"op": "add", "at": at})),
            CHit::Random => op(serde_json::json!({"op": "random"})),
            CHit::Bg => {
                if !matches!(mode, widgets::CloudMode::Select { .. }) {
                    return;
                }
                let off: Vec<(usize, String)> = tags.iter().enumerate().filter(|(_, t)| !ere::active(t)).map(|(i, t)| (i, ere::name(t).to_owned())).collect();
                let names: Vec<String> = off.iter().map(|(_, n)| n.clone()).collect();
                if names.is_empty() {
                    return;
                }
                widgets::edit_combo(&self.area, at, &names, "", None, move |c| {
                    let Some(c) = c else { return };
                    let mut t = tags.clone();
                    if let Some((i, _)) = off.iter().find(|(_, n)| *n == c) {
                        t[*i]["active"] = Value::Bool(true);
                    }
                    send(Value::Array(t));
                });
            }
        }
    }

    fn node_of_widget(&self, w: &Widget) -> String {
        let s = self.state.borrow();
        s.nodes.iter().find(|n| n.widgets.iter().any(|x| std::ptr::eq(x, w) || (x.key == w.key && x.value == w.value))).map(|n| n.id.clone()).unwrap_or_default()
    }

    /// Selected node ids, sorted for stable output.
    pub fn selected(&self) -> Vec<String> {
        let mut v: Vec<String> = self.state.borrow().sel.iter().cloned().collect();
        v.sort();
        v
    }

    /// Bounds of the selection in area coordinates, plus how many nodes it holds. `None` when
    /// nothing is selected — the floating toolbox uses this to follow the nodes.
    pub fn selection_box(&self) -> Option<(f64, f64, f64, f64, usize)> {
        let s = self.state.borrow();
        if s.sel.is_empty() {
            return None;
        }
        let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for n in s.nodes.iter().filter(|n| s.sel.contains(&n.id)) {
            b = [b[0].min(n.pos.0), b[1].min(n.pos.1 - TITLE_H), b[2].max(n.pos.0 + n.size.0), b[3].max(n.pos.1 + n.body_h())];
        }
        if b[0] > b[2] {
            return None;
        }
        let (x, y) = s.view.to_screen((b[0], b[1]));
        Some((x, y, (b[2] - b[0]) * s.view.zoom, (b[3] - b[1]) * s.view.zoom, s.sel.len()))
    }

    /// Body colour of the first selected node, for the toolbox swatch.
    pub fn selection_color(&self) -> Option<u32> {
        let s = self.state.borrow();
        s.nodes.iter().find(|n| s.sel.contains(&n.id)).and_then(|n| n.bgcolor)
    }

    /// Current on-canvas size of a node (grown by layout), if shown.
    pub fn node_size(&self, id: &str) -> Option<(f64, f64)> {
        self.state.borrow().nodes.iter().find(|n| n.id == id).map(|n| n.size)
    }

    /// Whether `id` can take exactly `size`: wide enough for the resize grip and tall
    /// enough for its own content at that width.
    pub fn fits_size(&self, id: &str, (w, h): (f64, f64)) -> bool {
        let s = self.state.borrow();
        let Some(n) = s.nodes.iter().find(|n| n.id == id && n.io.is_none() && !n.reroute) else { return false };
        if w < 120.0 || h < 44.0 {
            return false;
        }
        let mut t = n.clone();
        t.size = (w, 1.0);
        t.relayout();
        t.size.1 <= h + 0.5
    }

    pub fn select(&self, ids: &[String]) {
        let mut s = self.state.borrow_mut();
        s.sel = ids.iter().cloned().collect();
        s.sel_group = None;
        drop(s);
        self.area.queue_draw();
    }

    /// Group selected by its title bar, if it still exists.
    pub fn selected_group(&self) -> Option<usize> {
        let s = self.state.borrow();
        s.sel_group.filter(|&g| g < s.groups.len())
    }

    pub fn select_group(&self, g: Option<usize>) {
        let mut s = self.state.borrow_mut();
        s.sel.clear();
        s.sel_group = g;
        drop(s);
        self.area.queue_draw();
    }

    /// Selected group in area coordinates (x, y, w) + its colour, for the group toolbox.
    pub fn group_box(&self) -> Option<(f64, f64, f64, Option<u32>)> {
        let s = self.state.borrow();
        let g = s.groups.get(s.sel_group?)?;
        let (x, y) = s.view.to_screen((g.rect[0], g.rect[1]));
        Some((x, y, g.rect[2] * s.view.zoom, g.color))
    }

    /// Id of the topmost node under canvas point `p`.
    pub fn node_at(&self, p: (f64, f64)) -> Option<String> {
        let s = self.state.borrow();
        s.hit_node(p).map(|i| s.nodes[i].id.clone())
    }

    /// Canvas point under the pointer (paste target).
    pub fn pointer(&self) -> (f64, f64) {
        let s = self.state.borrow();
        s.view.to_canvas(s.pointer)
    }

    /// Zoom/pan so every node is visible (falls back to reset when empty).
    pub fn fit_view(&self) {
        let (w, h) = (self.area.width() as f64, self.area.height() as f64);
        if w < 10.0 || h < 10.0 {
            self.pending_fit.set(true); // retried from connect_resize
            return;
        }
        self.pending_fit.set(false);
        let mut s = self.state.quiet();
        let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for n in &s.nodes {
            b = [b[0].min(n.pos.0), b[1].min(n.pos.1 - TITLE_H), b[2].max(n.pos.0 + n.size.0), b[3].max(n.pos.1 + n.body_h())];
        }
        if s.nodes.is_empty() || w < 10.0 || h < 10.0 {
            s.view = View { zoom: 1.0, offset: (40.0, 60.0) };
        } else {
            let m = 40.0;
            let zoom = ((w - 2.0 * m) / (b[2] - b[0])).min((h - 2.0 * m) / (b[3] - b[1])).clamp(transform::ZOOM_MIN, 1.0);
            let cx = (b[0] + b[2]) / 2.0;
            let cy = (b[1] + b[3]) / 2.0;
            s.view = View { zoom, offset: (w / 2.0 - cx * zoom, h / 2.0 - cy * zoom) };
        }
        drop(s);
        self.area.queue_draw();
    }

    #[allow(dead_code)]
    pub fn add_node(&self, node: Node) -> usize {
        let mut s = self.state.borrow_mut();
        let mut node = node;
        node.relayout();
        s.nodes.push(node);
        let i = s.nodes.len() - 1;
        s.order.push(i);
        drop(s);
        self.area.queue_draw();
        i
    }

    #[allow(dead_code)]
    pub fn add_link(&self, l: Link) {
        self.state.borrow_mut().links.push(l);
        self.area.queue_draw();
    }

    pub fn reset_view(&self) {
        self.pending_fit.set(false);
        self.state.quiet().view = View { zoom: 1.0, offset: (40.0, 60.0) };
        self.area.queue_draw();
    }

    /// Programmatic connection by node ids (used after the wire-drop node picker).
    /// Replacing an existing wire into `to_slot` mirrors `finish_link`.
    pub fn connect_ids(&self, from: &str, from_slot: usize, to: &str, to_slot: usize) {
        let mut s = self.state.borrow_mut();
        let (Some(fi), Some(ti)) = (
            s.nodes.iter().position(|n| n.id == from),
            s.nodes.iter().position(|n| n.id == to),
        ) else {
            return;
        };
        s.links.retain(|l| !(l.to == ti && l.to_slot == to_slot));
        s.links.push(Link { from: fi, from_slot, to: ti, to_slot, parent: None });
        drop(s);
        self.area.queue_draw();
    }


    /// Run `f` every frame while the canvas moves (and shortly after): for widgets placed over it.
    pub fn follow(&self, f: impl Fn() + 'static) {
        self.state.follow(Rc::new(f));
    }

    fn setup_input(&self) {
        // Track pointer for zoom anchoring (scroll events carry no position).
        let motion = gtk::EventControllerMotion::new();
        let (st, area) = (self.state.clone(), self.area.clone());
        motion.connect_motion(move |_, x, y| {
            let mut s = st.quiet();
            s.pointer = (x, y);
            let c = s.view.to_canvas((x, y));
            let tip = s.hit_node(c).map(|i| (i, &s.nodes[i])).map(|(i, n)| match s.widget_hit(i, c) {
                Some((wi, _)) => n.widgets[wi].tip.clone(),
                None => match s.errors.iter().find(|e| e.0 == n.id) {
                    Some(e) => format!("⚠ {}", e.1),
                    None => n.tip.clone(),
                },
            });
            let cur = s.cursor_at(c);
            let hov = if s.drag.is_none() { s.hit_slot(c, 9.0 / s.view.zoom) } else { None };
            let mut d: Vec<[f64; 4]> = Vec::new();
            if hov != s.hover {
                d.extend([hov, s.hover].into_iter().flatten().filter(|h| h.0 < s.nodes.len()).map(|h| s.node_rect(h.0)));
                s.hover = hov;
            }
            let hot = s.hot_grip().filter(|_| s.drag.is_none());
            if hot != s.hot {
                d.extend([hot, s.hot].into_iter().flatten().filter_map(|h| s.grip_rect(h)));
                s.hot = hot;
            }
            d.extend(s.io_rects().into_iter().filter(|r| c.0 >= r[0] - 40.0 && c.0 <= r[0] + r[2] + 40.0 && c.1 >= r[1] - 40.0 && c.1 <= r[1] + r[3] + 40.0));
            drop(s);
            if !d.is_empty() {
                st.damage(d);
                area.queue_draw();
            }
            if area.cursor().and_then(|k| k.name()).as_deref() != cur {
                area.set_cursor_from_name(cur);
            }
            let tip = tip.filter(|t| !t.is_empty());
            if area.tooltip_text().map(|t| t.to_string()) != tip {
                area.set_tooltip_text(tip.as_deref());
            }
        });
        self.area.add_controller(motion);

        // Scroll = zoom around pointer. Smooth (touchpad) deltas are fractional; powf handles both.
        let scroll = gtk::EventControllerScroll::new(gtk::EventControllerScrollFlags::VERTICAL);
        let (st, area) = (self.state.clone(), self.area.clone());
        scroll.connect_scroll(move |c, _, dy| {
            let ctrl = c.current_event_state().contains(gdk::ModifierType::CONTROL_MASK);
            let mut s = st.quiet();
            if s.scroll_text(dy, ctrl) {
                drop(s);
                st.touch();
                area.queue_draw();
                return gtk::glib::Propagation::Stop;
            }
            let p = s.pointer;
            s.view.zoom_at(p, 1.1f64.powf(-dy));
            drop(s);
            st.zoom_step();
            area.queue_draw();
            gtk::glib::Propagation::Stop
        });
        self.area.add_controller(scroll);

        // Double-click: activate (open subgraph).
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_PRIMARY).build();
        let (st, cb, rn, area) = (self.state.clone(), self.on_activate.clone(), self.on_rename.clone(), self.area.clone());
        let grn = self.on_group_rename.clone();
        click.connect_pressed(move |_, n, x, y| {
            if n != 2 {
                return;
            }
            let (id, c) = {
                let s = st.borrow();
                let c = s.view.to_canvas((x, y));
                let hit = s.order.iter().rev().map(|&i| &s.nodes[i]).find(|n| n.contains(c));
                // Title text (right of the collapse / subgraph square, which keeps its
                // double-click-to-enter): rename in place.
                if let Some(n) = hit.filter(|n| s.detail() && n.io.is_none() && !n.reroute && c.1 <= n.pos.1 && c.0 > n.pos.0 + TITLE_H) {
                    let (a, b) = (s.view.to_screen((n.pos.0, n.pos.1 - TITLE_H)), s.view.to_screen((n.pos.0 + n.size.0, n.pos.1)));
                    let r = [a.0 as i32, a.1 as i32, (b.0 - a.0) as i32, (b.1 - a.1) as i32];
                    let (id, rn) = (n.id.clone(), rn.clone());
                    let title = n.title.clone();
                    drop(s);
                    widgets::edit_title(&area, r, &title, move |t| {
                        if let Some(f) = rn.borrow().as_ref() {
                            f(&id, t);
                        }
                    });
                    return;
                }
                // Group title bar (no node on top): rename in place, like node titles.
                if let Some(gi) = hit.is_none().then(|| s.hit_group(c)).flatten() {
                    let g = &s.groups[gi];
                    let hh = 34.0f64.max(26.0 / s.view.zoom);
                    let (a, b) = (s.view.to_screen((g.rect[0], g.rect[1])), s.view.to_screen((g.rect[0] + g.rect[2], g.rect[1] + hh)));
                    let r = [a.0 as i32, a.1 as i32, (b.0 - a.0) as i32, (b.1 - a.1) as i32];
                    let (title, grn) = (g.title.clone(), grn.clone());
                    drop(s);
                    widgets::edit_title(&area, r, &title, move |t| {
                        if let Some(f) = grn.borrow().as_ref() {
                            f(gi, t);
                        }
                    });
                    return;
                }
                // On a widget row: no activation. On a node: its id. Empty space: "".
                (hit.map_or(Some(String::new()), |n| (!s.detail() || n.widget_at(c).is_none()).then(|| n.id.clone())), c)
            };
            if let (Some(id), Some(f)) = (id, cb.borrow().as_ref()) {
                f(&id, c);
            }
        });
        self.area.add_controller(click);

        // Primary drag: socket → wire, node body → move, empty space → pan.
        // Middle drag: always pan (Helvum).
        {
            let drag = gtk::GestureDrag::builder().button(gdk::BUTTON_PRIMARY).build();
            let (st, area, change) = (self.state.clone(), self.area.clone(), self.on_change.clone());
            let press = st.clone();
            let begin = move |g: &gtk::GestureDrag, x: f64, y: f64| {
                // Take keyboard focus from the side panels: an entry there commits on
                // focus-out, and Delete/Ctrl+S must reach the canvas again.
                area.grab_focus();
                let shift = g
                    .current_event()
                    .map(|e| e.modifier_state().contains(gdk::ModifierType::SHIFT_MASK))
                    .unwrap_or(false);
                let ctrl = g
                    .current_event()
                    .map(|e| e.modifier_state().contains(gdk::ModifierType::CONTROL_MASK))
                    .unwrap_or(false);
                let mut s = st.quiet();
                let (aw, ah) = (area.width() as f64, area.height() as f64);
                if let Some(b) = banner(&s, aw).filter(|b| x >= b[0] && x <= b[0] + b[2] && y >= b[1] && y <= b[1] + b[3]) {
                    let i = ((y - b[1] - 2.0) / ERR_LINE).max(0.0) as usize;
                    if i == 0 && x > b[0] + b[2] - 28.0 {
                        s.errors.clear();
                    } else if let Some((id, _)) = s.errors.get(i).filter(|_| i < ERR_SHOWN).cloned() {
                        if let Some(n) = s.nodes.iter().find(|n| n.id == id) {
                            let z = s.view.zoom;
                            let (cx, cy) = (n.pos.0 + n.size.0 / 2.0, n.pos.1 + n.body_h() / 2.0);
                            s.view.offset = (aw / 2.0 - cx * z, ah / 2.0 - cy * z);
                            s.sel.clear();
                            s.sel.insert(id);
                        }
                    }
                    drop(s);
                    area.queue_draw();
                    return;
                }
                if minimap(&s, aw, ah).is_some_and(|(r, _)| x >= r[0] && x <= r[0] + r[2] && y >= r[1] && y <= r[1] + r[3]) {
                    mini_pan(&mut s, (x, y), aw, ah);
                    s.drag = Some(Drag::Mini);
                    drop(s);
                    area.queue_draw();
                    return;
                }
                s.sel_group = None;
                let c = s.view.to_canvas((x, y));
                let r = 9.0 / s.view.zoom; // constant ~9 screen px, whatever the zoom
                // Resize triangle first; a socket wins only when pressed within ~5 px of its centre.
                if let Some(idx) = s.grip_node(c).filter(|_| s.hit_slot(c, 5.0 / s.view.zoom).is_none()) {
                    let start = s.nodes[idx].size;
                    let id = s.nodes[idx].id.clone();
                    s.sel.clear();
                    s.sel.insert(id);
                    s.drag = Some(Drag::Resize { idx, start, snap: shift || s.snap_always });
                    drop(s);
                    area.queue_draw();
                    return;
                }
                if let Some((idx, out, si)) = s.hit_slot(c, r) {
                    if out {
                        // Shift de-anchors the far end: the wire keeps hanging from the
                        // input it fed and follows the cursor looking for a new output.
                        if shift {
                            if let Some(li) = s.links.iter().rposition(|l| l.from == idx && l.from_slot == si) {
                                let l = s.links.remove(li);
                                let ty = s.nodes[l.to].inputs[l.to_slot].ty.clone();
                                s.drag = Some(Drag::Link(LinkDrag {
                                    node: l.to,
                                    slot: l.to_slot,
                                    out: false,
                                    ty,
                                    to: c,
                                    changed: true,
                                    parent: None,
                                }));
                                drop(s);
                                area.queue_draw();
                                return;
                            }
                        }
                        let ty = s.nodes[idx].outputs[si].ty.clone();
                        s.drag = Some(Drag::Link(LinkDrag {
                            node: idx,
                            slot: si,
                            out: true,
                            ty,
                            to: c,
                            changed: false,
                            parent: None,
                        }));
                        drop(s);
                        area.queue_draw();
                        return;
                    }
                    // Dragging off a connected input takes that wire with it (anchored at
                    // its output, i.e. the other end).
                    if let Some(li) = s.links.iter().position(|l| l.to == idx && l.to_slot == si) {
                        let l = s.links.remove(li);
                        let ty = s.nodes[l.from].outputs[l.from_slot].ty.clone();
                        s.drag = Some(Drag::Link(LinkDrag {
                            node: l.from,
                            slot: l.from_slot,
                            out: true,
                            ty,
                            to: c,
                            changed: true,
                            parent: l.parent,
                        }));
                        drop(s);
                        area.queue_draw();
                        return;
                    }
                    // An empty input starts a wire looking for an output; a widget row's dot
                    // is one of those, so pulling it turns the parameter into a link.
                    let ty = s.nodes[idx].inputs[si].ty.clone();
                    s.drag = Some(Drag::Link(LinkDrag { node: idx, slot: si, out: false, ty, to: c, changed: false, parent: None }));
                    drop(s);
                    area.queue_draw();
                    return;
                }
                let hs = grip(s.view.zoom);
                let hit = s.order.iter().rposition(|&i| s.nodes[i].contains(c));
                if hit.is_none() {
                    let alt = g
                        .current_event()
                        .map(|e| e.modifier_state().contains(gdk::ModifierType::ALT_MASK))
                        .unwrap_or(false);
                    if let Some(id) = s.hit_reroute(c) {
                        let start = s.reroutes.iter().find(|r| r.id == id).map_or(c, |r| r.pos);
                        // Shift: a new wire leaving the reroute (from the output feeding it).
                        let src = s.links.iter().find(|l| crate::workflow::reroute_chain(&s.reroutes, l.parent).contains(&id)).copied();
                        s.drag = Some(match src.filter(|_| shift) {
                            Some(l) => {
                                let ty = s.nodes[l.from].outputs[l.from_slot].ty.clone();
                                Drag::Link(LinkDrag { node: l.from, slot: l.from_slot, out: true, ty, to: c, changed: false, parent: Some(id) })
                            }
                            None => Drag::Reroute { id, grab: (c.0 - start.0, c.1 - start.1), start, created: false },
                        });
                        drop(s);
                        area.queue_draw();
                        return;
                    }
                    // Alt + drag on a wire: drop a reroute there and drag it (litegraph).
                    if alt {
                        if let Some((li, before)) = s.hit_wire(c, 6.0 / s.view.zoom) {
                            if let Some(id) = s.split_wire(li, before, c) {
                                s.drag = Some(Drag::Reroute { id, grab: (0.0, 0.0), start: c, created: true });
                                drop(s);
                                area.queue_draw();
                                return;
                            }
                        }
                    }
                }
                // Group corner grip (litegraph `isInResize`): only when no node covers it.
                let gcorner = if hit.is_some() { None } else {
                    s.groups.iter().rposition(|g| {
                        let (rx, ry) = (if resize_left() { g.rect[0] } else { g.rect[0] + g.rect[2] }, g.rect[1] + g.rect[3]);
                        let u = if resize_left() { c.0 - rx } else { rx - c.0 };
                        u >= 0.0 && c.1 <= ry && u + (ry - c.1) < hs
                    })
                };
                if let Some(idx) = gcorner {
                    let start = s.groups[idx].rect;
                    s.sel.clear();
                    s.drag = Some(Drag::GroupResize { idx, start, snap: shift || s.snap_always });
                    drop(s);
                    area.queue_draw();
                    return;
                }
                if let Some(oi) = hit {
                    // Litegraph's collapse button: the square at the node's top-left title
                    // corner (one click toggles). It sits above the body, so test it before
                    // the widget/body paths.
                    let n = &s.nodes[s.order[oi]];
                    let collapse_hit = s.detail()
                        && n.io.is_none()
                        && c.0 >= n.pos.0
                        && c.0 <= n.pos.0 + TITLE_H
                        && c.1 >= n.pos.1 - TITLE_H
                        && c.1 <= n.pos.1;
                    if collapse_hit {
                        let idx = s.order.remove(oi);
                        s.order.push(idx);
                        let id = s.nodes[idx].id.clone();
                        if !s.sel.contains(&id) {
                            s.sel.clear();
                            s.sel.insert(id.clone());
                        }
                        s.drag = None;
                        let mut changed = false;
                        if !s.nodes[idx].subgraph {
                            s.toggle_collapse(&id);
                            changed = true;
                        } else if let Some(src) = s.pending_collapse.take() {
                            // Second press of a double-click: cancel; the activate gesture enters it.
                            src.remove();
                        } else {
                            let delay = gtk::Settings::default().map_or(400, |g| g.gtk_double_click_time().max(0) as u64);
                            let (st2, area2, change2) = (st.clone(), area.clone(), change.clone());
                            s.pending_collapse = Some(gtk::glib::timeout_add_local_once(Duration::from_millis(delay), move || {
                                {
                                    let mut s = st2.borrow_mut();
                                    s.pending_collapse = None;
                                    s.toggle_collapse(&id);
                                }
                                area2.queue_draw();
                                if let Some(f) = change2.borrow().as_ref() {
                                    f();
                                }
                            }));
                        }
                        drop(s);
                        area.queue_draw();
                        if changed {
                            if let Some(f) = change.borrow().as_ref() {
                                f();
                            }
                        }
                        return;
                    }
                    let idx = s.order.remove(oi);
                    s.order.push(idx); // raise to top
                    let id = s.nodes[idx].id.clone();
                    if !shift && !ctrl {
                        if let Some((wi, zone)) = s.widget_hit(idx, c).filter(|(wi, _)| !s.widget_disabled(idx, *wi)) {
                            if !s.sel.contains(&id) {
                                s.sel.clear();
                                s.sel.insert(id.clone());
                            }
                            let base = s.nodes[idx].widgets[wi].value.clone();
                            s.drag = Some(Drag::Widget { node: idx, w: wi, zone, base, moved: false });
                            drop(s);
                            area.queue_draw();
                            return;
                        }
                    }
                    if shift || ctrl {
                        // Shift/Ctrl toggle membership; a node that just left the selection
                        // is not dragged.
                        if !s.sel.insert(id.clone()) {
                            s.sel.remove(&id);
                            s.drag = None;
                            drop(s);
                            area.queue_draw();
                            return;
                        }
                    } else if !s.sel.contains(&id) {
                        s.sel.clear();
                        s.sel.insert(id);
                    }
                    if !shift && !ctrl && s.picture_at(c).is_some() {
                        s.drag = None; // the picture is dragged out instead (`Canvas::picture_at`)
                        drop(s);
                        area.queue_draw();
                        return;
                    }
                    let mut start: Vec<(usize, (f64, f64))> = s
                        .order
                        .iter()
                        .copied()
                        .filter(|&i| s.sel.contains(&s.nodes[i].id) && !s.nodes[i].pinned)
                        .map(|i| (i, s.nodes[i].pos))
                        .collect();
                    if start.is_empty() {
                        start.push((idx, s.nodes[idx].pos));
                    }
                    let p = s.nodes[idx].pos;
                    s.drag = Some(Drag::Nodes { idx, grab: (c.0 - p.0, c.1 - p.1), start });
                } else if let Some(gi) = s.hit_group(c) {
                    let r = s.groups[gi].rect;
                    let nodes: Vec<(usize, (f64, f64))> = s
                        .order
                        .iter()
                        .copied()
                        .filter(|&i| {
                            let n = &s.nodes[i];
                            let (cx, cy) = (n.pos.0 + n.size.0 / 2.0, n.pos.1 + n.body_h() / 2.0);
                            cx >= r[0] && cx <= r[0] + r[2] && cy >= r[1] && cy <= r[1] + r[3]
                        })
                        .filter(|&i| !s.nodes[i].pinned)
                        .map(|i| (i, s.nodes[i].pos))
                        .collect();
                    s.sel.clear();
                    s.sel_group = Some(gi);
                    s.drag = Some(Drag::Group { idx: gi, start: r, nodes, grab: c });
                } else if ctrl {
                    s.drag = Some(Drag::Band { start: c, end: c });
                } else {
                    s.sel.clear();
                    s.drag = Some(Drag::Pan { start_offset: s.view.offset });
                }
            };
            drag.connect_drag_begin(move |g, x, y| {
                let was = press.borrow().sig();
                begin(g, x, y);
                press.settle(was);
            });
            let (st, area) = (self.state.clone(), self.area.clone());
            drag.connect_drag_update(move |g, dx, dy| {
                let Some((sx, sy)) = g.start_point() else { return };
                let shared = &st;
                let mut s = shared.quiet();
                // Rects to repaint: where the dragged things were, and (below) where they are.
                let moved: Option<Vec<usize>> = match &s.drag {
                    Some(Drag::Nodes { start, .. }) => Some(start.iter().map(|x| x.0).collect()),
                    Some(Drag::Resize { idx, .. }) => Some(vec![*idx]),
                    Some(Drag::Widget { node, .. }) => Some(vec![*node]),
                    _ => None,
                };
                let whole = matches!(s.drag, Some(Drag::Reroute { .. } | Drag::Group { .. } | Drag::GroupResize { .. })) || moved.as_ref().is_some_and(|m| m.len() > 60);
                let mut dirty = match (&moved, &s.drag) {
                    (Some(m), _) if !whole => s.reach(m),
                    (_, Some(Drag::Link(_))) => s.io_rects(),
                    _ => Vec::new(),
                };
                let st = &mut *s;
                let view = st.view;
                if matches!(st.drag, Some(Drag::Mini)) {
                    mini_pan(st, (sx + dx, sy + dy), area.width() as f64, area.height() as f64);
                    drop(s);
                    area.queue_draw();
                    return;
                }
                match &mut st.drag {
                    Some(Drag::Reroute { id, grab, .. }) => {
                        let c = view.to_canvas((sx + dx, sy + dy));
                        let (id, grab) = (*id, *grab);
                        if let Some(r) = st.reroutes.iter_mut().find(|r| r.id == id) {
                            r.pos = (c.0 - grab.0, c.1 - grab.1);
                        }
                    }
                    Some(Drag::Nodes { idx, grab, start }) => {
                        let c = view.to_canvas((sx + dx, sy + dy));
                        let base = start.iter().find(|(i, _)| i == idx).map(|(_, p)| *p).unwrap_or(st.nodes[*idx].pos);
                        let d = (c.0 - grab.0 - base.0, c.1 - grab.1 - base.1);
                        for (i, p) in start.iter() {
                            st.nodes[*i].pos = (p.0 + d.0, p.1 + d.1);
                        }
                    }
                    Some(Drag::Group { idx, start, nodes, grab }) => {
                        let c = view.to_canvas((sx + dx, sy + dy));
                        let d = (c.0 - grab.0, c.1 - grab.1);
                        st.groups[*idx].rect = [start[0] + d.0, start[1] + d.1, start[2], start[3]];
                        for (i, p) in nodes.iter() {
                            st.nodes[*i].pos = (p.0 + d.0, p.1 + d.1);
                        }
                    }
                    Some(Drag::GroupResize { idx, start, snap }) => {
                        let c = view.to_canvas((sx + dx, sy + dy));
                        let grid = if *snap { st.snap_grid } else { 0.0 };
                        let g = &mut st.groups[*idx].rect;
                        if resize_left() {
                            let right = start[0] + start[2];
                            g[2] = snap_to(right - c.0, grid).max(140.0);
                            g[0] = right - g[2];
                        } else {
                            g[2] = snap_to(c.0 - start[0], grid).max(140.0);
                        }
                        g[3] = snap_to(c.1 - start[1], grid).max(80.0);
                    }
                    Some(Drag::Resize { idx, snap, .. }) => {
                        let c = view.to_canvas((sx + dx, sy + dy));
                        let grid = if *snap { st.snap_grid } else { 0.0 };
                        let n = &mut st.nodes[*idx];
                        let (w, h) = (if resize_left() { n.pos.0 + n.size.0 - c.0 } else { c.0 - n.pos.0 }, c.1 - n.pos.1);
                        let right = n.pos.0 + n.size.0;
                        n.size = (snap_to(w, grid).max(120.0), snap_to(h, grid).max(44.0));
                        if resize_left() {
                            n.pos.0 = right - n.size.0;
                        }
                        st.nodes[*idx].relayout();
                    }
                    Some(Drag::Band { end, .. }) => *end = view.to_canvas((sx + dx, sy + dy)),
                    Some(Drag::Pan { start_offset }) => st.view.offset = (start_offset.0 + dx, start_offset.1 + dy),
                    Some(Drag::Link(d)) => d.to = view.to_canvas((sx + dx, sy + dy)),
                    Some(Drag::Widget { node, w, zone, base, moved }) => {
                        let wd = &mut st.nodes[*node].widgets[*w];
                        let lora = *zone == Zone::Aux && matches!(wd.kind, WKind::Lora(_));
                        if !lora && (*zone != Zone::Main || !matches!(wd.kind, WKind::Int { .. } | WKind::Float { .. })) {
                            return;
                        }
                        if dx.abs() > 4.0 {
                            *moved = true;
                        }
                        if *moved {
                            let steps = (dx / 6.0).trunc();
                            if lora {
                                let v = ((widgets::as_num(&base["strength"]) + steps * 0.05) * 100.0).round() / 100.0;
                                wd.value = widgets::lora_with(base, "strength", Value::from(v));
                            } else {
                                wd.value = widgets::num_value(&wd.kind, widgets::as_num(base) + steps * widgets::step_of(&wd.kind));
                            }
                        }
                    }
                    Some(Drag::Mini) | None => return,
                }
                if let Some(m) = moved.filter(|_| !whole) {
                    dirty.extend(s.reach(&m));
                }
                drop(s);
                if whole {
                    shared.touch();
                } else {
                    shared.damage(dirty);
                }
                area.queue_draw();
            });
            let (st, area, cb, me) = (self.state.clone(), self.area.clone(), self.on_change.clone(), self.clone());
            drag.connect_drag_end(move |g, _, _| {
                let shift = g
                    .current_event()
                    .map(|e| e.modifier_state().contains(gdk::ModifierType::SHIFT_MASK))
                    .unwrap_or(false);
                let mut s = st.quiet();
                let band = matches!(s.drag, Some(Drag::Band { .. }));
                let link = matches!(s.drag, Some(Drag::Link(_)));
                let r = 9.0 / s.view.zoom;
                let mut changed = false;
                let mut widget_act = None;
                let mut link_release = None;
                match s.drag.take() {
                    Some(Drag::Widget { node, w, zone, moved, .. }) => widget_act = Some((node, w, zone, moved)),
                    Some(Drag::Link(mut d)) => {
                        let connected = s.finish_link(&mut d, r);
                        changed = d.changed;
                        if !connected {
                            link_release = Some((
                                s.nodes[d.node].id.clone(),
                                d.slot,
                                d.out,
                                d.ty.clone(),
                                d.to,
                            ));
                        }
                    }
                    Some(Drag::Nodes { start, .. }) => {
                        if shift || s.snap_always {
                            let grid = s.snap_grid;
                            for (i, _) in start.iter() {
                                let n = &mut s.nodes[*i];
                                n.pos = (snap_to(n.pos.0, grid), snap_to(n.pos.1, grid));
                            }
                        }
                        changed = start.iter().any(|(i, p)| s.nodes[*i].pos != *p);
                    }
                    Some(Drag::Resize { idx, start, .. }) => changed = s.nodes[idx].size != start,
                    Some(Drag::Reroute { id, start, created, .. }) => {
                        changed = created || s.reroutes.iter().any(|r| r.id == id && r.pos != start)
                    }
                    Some(Drag::GroupResize { idx, start, .. }) => changed = s.groups[idx].rect != start,
                    Some(Drag::Group { idx, start, nodes, .. }) => {
                        // Snap the group's origin; its nodes ride along by the same offset.
                        if shift || s.snap_always {
                            let grid = s.snap_grid;
                            let r = s.groups[idx].rect;
                            let d = (snap_to(r[0], grid) - r[0], snap_to(r[1], grid) - r[1]);
                            s.groups[idx].rect = [r[0] + d.0, r[1] + d.1, snap_to(r[2], grid).max(grid), snap_to(r[3], grid).max(grid)];
                            for (i, _) in nodes.iter() {
                                let n = &mut s.nodes[*i];
                                n.pos = (n.pos.0 + d.0, n.pos.1 + d.1);
                            }
                        }
                        changed = s.groups[idx].rect != start || nodes.iter().any(|(i, p)| s.nodes[*i].pos != *p)
                    }
                    Some(Drag::Band { start, end }) => {
                        let band = [
                            start.0.min(end.0),
                            start.1.min(end.1),
                            (end.0 - start.0).abs(),
                            (end.1 - start.1).abs(),
                        ];
                        if band[2] > 4.0 || band[3] > 4.0 {
                            let ids: Vec<String> = s
                                .order
                                .iter()
                                .filter(|&&i| {
                                    let n = &s.nodes[i];
                                    let r = [n.pos.0, n.pos.1 - TITLE_H, n.size.0, n.body_h() + TITLE_H];
                                    r[0] <= band[0] + band[2]
                                        && r[0] + r[2] >= band[0]
                                        && r[1] <= band[1] + band[3]
                                        && r[1] + r[3] >= band[1]
                                })
                                .map(|&i| s.nodes[i].id.clone())
                                .collect();
                            s.sel.extend(ids);
                        }
                    }
                    _ => {}
                }
                let scrubbed = widget_act.filter(|a| a.3).and_then(|(n, w, ..)| {
                    let n = s.nodes.get(n)?;
                    Some((n.id.clone(), n.widgets.get(w)?.key.clone(), n.widgets.get(w)?.value.clone()))
                });
                drop(s);
                if changed || band || link {
                    st.touch();
                }
                area.queue_draw();
                if changed {
                    if let Some(f) = cb.borrow().as_ref() {
                        f();
                    }
                }
                if let Some((id, slot, out, ty, pos)) = link_release {
                    if let Some(f) = me.on_link_menu.borrow().as_ref() {
                        f(&id, slot, out, &ty, pos);
                    }
                }
                match (widget_act, scrubbed) {
                    (_, Some((id, key, v))) => me.emit(&id, &key, v, true),
                    (Some((n, w, zone, false)), _) => me.activate_widget(n, w, zone),
                    _ => {}
                }
            });
            self.area.add_controller(drag);
        }
        {
            let drag = gtk::GestureDrag::builder().button(gdk::BUTTON_MIDDLE).build();
            let st = self.state.clone();
            drag.connect_drag_begin(move |_, _, _| {
                let mut s = st.quiet();
                s.drag = Some(Drag::Pan { start_offset: s.view.offset });
            });
            let (st, area) = (self.state.clone(), self.area.clone());
            drag.connect_drag_update(move |_, dx, dy| {
                let mut s = st.quiet();
                if let Some(Drag::Pan { start_offset }) = s.drag {
                    s.view.offset = (start_offset.0 + dx, start_offset.1 + dy);
                    drop(s);
                    area.queue_draw();
                }
            });
            let st = self.state.clone();
            drag.connect_drag_end(move |_, _, _| st.quiet().drag = None);
            self.area.add_controller(drag);
        }
        // Right click: report the target; the workspace shows the menu.
        let click = gtk::GestureClick::builder().button(gdk::BUTTON_SECONDARY).build();
        let (st, cb) = (self.state.clone(), self.on_context.clone());
        click.connect_pressed(move |_, _, x, y| {
            let mut s = st.borrow_mut();
            let c = s.view.to_canvas((x, y));
            let hit = match s.hit_node(c) {
                // Right-clicking an unselected node selects it, as in every other editor.
                Some(i) => {
                    let id = s.nodes[i].id.clone();
                    if !s.sel.contains(&id) {
                        s.sel.clear();
                        s.sel.insert(id.clone());
                    }
                    // A widget row has its own menu (Power Lora rows, converted parameters…).
                    match s.widget_hit(i, c) {
                        Some((w, _)) => Hit::Widget(id, w),
                        None => Hit::Node(id),
                    }
                }
                None => match (s.hit_reroute(c), s.hit_wire(c, 6.0 / s.view.zoom), s.group_at(c)) {
                    (Some(r), ..) => Hit::Reroute(r),
                    (_, Some((li, before)), _) => Hit::Wire(li, before, c),
                    (.., Some(g)) => Hit::Group(g),
                    _ => Hit::Empty,
                },
            };
            drop(s);
            if let Some(f) = cb.borrow().as_ref() {
                f(x, y, hit);
            }
        });
        self.area.add_controller(click);
    }
}

/// Mask tint and numbered boxes over a preview drawn at `k` (image px → canvas units).
fn draw_overlay(cr: &gtk::cairo::Context, o: &Overlay, images: &HashMap<String, Option<gtk::cairo::ImageSurface>>, (iw, ih): (f64, f64), k: f64) {
    if let Some(Some(m)) = o.mask.as_ref().and_then(|key| images.get(key)) {
        cr.save().ok();
        cr.scale(iw / m.width() as f64, ih / m.height() as f64);
        cr.set_source_rgba(214.0 / 255.0, 64.0 / 255.0, 230.0 / 255.0, 0.55);
        cr.mask_surface(m, 0.0, 0.0).ok();
        cr.restore().ok();
    }
    cr.set_line_width(1.5 / k);
    cr.set_font_size(11.0 / k);
    for (i, (b, cut)) in o.boxes.iter().enumerate() {
        let c = if *cut { CUT_COLOR } else { BOX_COLORS[i % BOX_COLORS.len()] };
        rgb(cr, c);
        cr.rectangle(b[0] * iw, b[1] * ih, b[2] * iw, b[3] * ih);
        let dash = [6.0 / k, 4.0 / k];
        cr.set_dash(if *cut { &dash } else { &[] }, 0.0);
        cr.stroke().ok();
        cr.set_dash(&[], 0.0);
        cr.rectangle(b[0] * iw, b[1] * ih, 14.0 / k, 14.0 / k);
        cr.fill().ok();
        rgb(cr, 0x000000);
        cr.move_to(b[0] * iw + 3.0 / k, b[1] * ih + 11.0 / k);
        cr.show_text(&(i + 1).to_string()).ok();
    }
}

fn rgb(cr: &gtk::cairo::Context, hex: u32) {
    cr.set_source_rgb(
        ((hex >> 16) & 0xff) as f64 / 255.0,
        ((hex >> 8) & 0xff) as f64 / 255.0,
        (hex & 0xff) as f64 / 255.0,
    );
}

fn rgba(cr: &gtk::cairo::Context, hex: u32, a: f64) {
    cr.set_source_rgba(
        ((hex >> 16) & 0xff) as f64 / 255.0,
        ((hex >> 8) & 0xff) as f64 / 255.0,
        (hex & 0xff) as f64 / 255.0,
        a,
    );
}

/// "#rrggbb" / "#rgb" (litegraph node/group colors). Alpha suffixes are ignored.
pub fn parse_color(s: &str) -> Option<u32> {
    let h = s.strip_prefix('#')?;
    match h.len() {
        3 | 4 => {
            let v = u32::from_str_radix(&h[..3], 16).ok()?;
            Some(((v >> 8) & 0xf) * 0x110000 + ((v >> 4) & 0xf) * 0x1100 + (v & 0xf) * 0x11)
        }
        6 | 8 => u32::from_str_radix(&h[..6], 16).ok(),
        _ => None,
    }
}

/// Node outline in its litegraph shape: box = square corners, card = only the top ones rounded.
fn shaped(cr: &gtk::cairo::Context, shape: i64, x: f64, y: f64, w: f64, h: f64, r: f64) {
    match shape {
        1 => cr.rectangle(x, y, w, h),
        4 => {
            cr.new_sub_path();
            cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
            cr.line_to(x + w, y + h);
            cr.line_to(x, y + h);
            cr.arc(x + r, y + r, r, PI, 1.5 * PI);
            cr.close_path();
        }
        _ => rounded_rect(cr, x, y, w, h, r),
    }
}

/// The title bar's outline: [`shaped`]'s top corners, square at the bottom.
fn title_path(cr: &gtk::cairo::Context, shape: i64, x: f64, y: f64, w: f64, h: f64, r: f64) {
    shaped(cr, if shape == 1 { 1 } else { 4 }, x, y, w, h, r);
}

/// Radius of a node body's bottom corners.
fn corner_radius(shape: i64, r: f64) -> f64 {
    if matches!(shape, 1 | 4) { 0.0 } else { r }
}

/// Clip to a rect rounded out to whole device pixels: those clip by bounds, others by a mask.
fn clip_px(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64) {
    let (a, b) = (cr.user_to_device(x, y), cr.user_to_device(x + w, y + h));
    let out = |lo: f64| (lo + 0.01).floor();
    let up = |hi: f64| (hi - 0.01).ceil();
    let ((x0, y0), (x1, y1)) = match (cr.device_to_user(out(a.0), out(a.1)), cr.device_to_user(up(b.0), up(b.1))) {
        (Ok(p), Ok(q)) => (p, q),
        _ => ((x, y), (x + w, y + h)),
    };
    cr.rectangle(x0, y0, x1 - x0, y1 - y0);
    cr.clip();
}

fn rounded_rect(cr: &gtk::cairo::Context, x: f64, y: f64, w: f64, h: f64, r: f64) {
    cr.new_sub_path();
    cr.arc(x + w - r, y + r, r, -PI / 2.0, 0.0);
    cr.arc(x + w - r, y + h - r, r, 0.0, PI / 2.0);
    cr.arc(x + r, y + h - r, r, PI / 2.0, PI);
    cr.arc(x + r, y + r, r, PI, 1.5 * PI);
    cr.close_path();
}

/// Hit radius of a reroute dot (litegraph `Reroute.radius`).
const REROUTE_R: f64 = 10.0;

/// The polyline `link_path` draws (bezier sampled), for hit-testing wires.
fn wire_points(mode: i32, (ox, oy): (f64, f64), (ix, iy): (f64, f64)) -> Vec<(f64, f64)> {
    match mode {
        0 => {
            let (ax, bx) = (ox + 10.0, ix - 10.0);
            let mid = (ax + bx) * 0.5;
            vec![(ox, oy), (ax, oy), (mid, oy), (mid, iy), (bx, iy), (ix, iy)]
        }
        1 => vec![(ox, oy), (ox + 15.0, oy), (ix - 15.0, iy), (ix, iy)],
        _ => {
            let cd = f64::max(30.0, (ix - ox).hypot(iy - oy) * 0.25);
            let (p1, p2) = ((ox + cd, oy), (ix - cd, iy));
            (0..=24)
                .map(|k| {
                    let t = k as f64 / 24.0;
                    let u = 1.0 - t;
                    let (a, b, c, d) = (u * u * u, 3.0 * u * u * t, 3.0 * u * t * t, t * t * t);
                    (a * ox + b * p1.0 + c * p2.0 + d * ix, a * oy + b * p1.1 + c * p2.1 + d * iy)
                })
                .collect()
        }
    }
}

/// Distance from `p` to segment `a`–`b`.
fn seg_dist(p: (f64, f64), a: (f64, f64), b: (f64, f64)) -> f64 {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let len = dx * dx + dy * dy;
    let t = if len == 0.0 { 0.0 } else { (((p.0 - a.0) * dx + (p.1 - a.1) * dy) / len).clamp(0.0, 1.0) };
    (p.0 - a.0 - t * dx).hypot(p.1 - a.1 - t * dy)
}

/// A link path in the mode `Comfy.LinkRenderMode` selects, mirroring litegraph's
/// `pathRenderer`: 0 straight (orthogonal H), 1 linear (diagonal), 2 spline (bezier).
fn link_path(cr: &gtk::cairo::Context, mode: i32, (ox, oy): (f64, f64), (ix, iy): (f64, f64)) {
    match mode {
        0 => {
            // Juts out of both sockets, then runs between the two middle columns.
            let (ax, bx) = (ox + 10.0, ix - 10.0);
            let mid = (ax + bx) * 0.5;
            cr.move_to(ox, oy);
            cr.line_to(ax, oy);
            cr.line_to(mid, oy);
            cr.line_to(mid, iy);
            cr.line_to(bx, iy);
            cr.line_to(ix, iy);
        }
        1 => {
            cr.move_to(ox, oy);
            cr.line_to(ox + 15.0, oy);
            cr.line_to(ix - 15.0, iy);
            cr.line_to(ix, iy);
        }
        _ => {
            let d = (ix - ox).hypot(iy - oy);
            let cd = f64::max(30.0, d * 0.25);
            cr.move_to(ox, oy);
            cr.curve_to(ox + cd, oy, ix - cd, iy, ix, iy);
        }
    }
}

/// The scene (background, groups, wires, nodes) as seen through `v`. Rings, bands and the HUD that
/// follow the pointer are [`draw_top`]'s.
fn draw(cr: &gtk::cairo::Context, s: &State, v: View, w: f64, h: f64) {
    // ponytail: cairo errors (OOM / invalid surface) are ignored with `.ok()`; nothing useful to recover.
    let pal = crate::theme::current();
    let bg = pal.comfy("bg-color", 0x202020);
    let ink = if pal.light { 0 } else { 0xffffff };
    rgb(cr, bg);
    cr.paint().ok();

    cr.save().ok();
    cr.translate(v.offset.0, v.offset.1);
    cr.scale(v.zoom, v.zoom);

    // Grid (only visible range; skipped when lines would be < 6px apart).
    if GRID * v.zoom >= 6.0 {
        let (x0, y0) = v.to_canvas((0.0, 0.0));
        let (x1, y1) = v.to_canvas((w, h));
        // Unblended hairlines: spreading each over two pixels cost more than all the groups.
        cr.set_antialias(gtk::cairo::Antialias::None);
        // Two strokes: faint minor lines, slightly brighter every 5th (litegraph-style).
        cr.set_line_width(1.0 / v.zoom);
        for (major, color) in [(false, crate::theme::mix(bg, ink, 0.027)), (true, crate::theme::mix(bg, ink, 0.063))] {
            rgb(cr, color);
            let step = |k: f64| ((k / GRID).round() as i64).rem_euclid(5) == 0;
            let mut x = (x0 / GRID).floor() * GRID;
            while x <= x1 { if step(x) == major { cr.move_to(x, y0); cr.line_to(x, y1); } x += GRID; }
            let mut y = (y0 / GRID).floor() * GRID;
            while y <= y1 { if step(y) == major { cr.move_to(x0, y); cr.line_to(x1, y); } y += GRID; }
            cr.stroke().ok();
        }
        cr.set_antialias(gtk::cairo::Antialias::Default);
    }

    let (vx0, vy0) = v.to_canvas((0.0, 0.0));
    let (vx1, vy1) = v.to_canvas((w, h));
    // Outlines, badges and shadows reach past a node's rect.
    let pad = 12.0 + 6.0 / v.zoom;
    let visible = |x: f64, y: f64, w: f64, h: f64| x + w + pad >= vx0 && x - pad <= vx1 && y + h + pad >= vy0 && y - pad <= vy1;
    cr.select_font_face("Sans", gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Normal);

    let prof = bench::on();
    let t = std::time::Instant::now();
    // Groups (behind everything).
    for g in &s.groups {
        let [x, y, gw, gh] = g.rect;
        if !visible(x, y, gw, gh) { continue; }
        let c = g.color.unwrap_or(0x3f789e);
        rgba(cr, c, 0.25);
        cr.rectangle(x, y, gw, gh);
        cr.fill().ok();
        rgba(cr, c, 0.6);
        cr.rectangle(x, y, gw, 34.0);
        cr.fill().ok();
        // Resize grip (litegraph draws a small triangle in the bottom-right corner).
        let (gl, sx) = (grip(v.zoom), if resize_left() { -1.0 } else { 1.0 });
        let cx = if resize_left() { x } else { x + gw };
        let hot = s.view.to_canvas(s.pointer);
        let on = (hot.0 - cx) * -sx >= 0.0 && (y + gh - hot.1) >= 0.0 && (hot.0 - cx) * -sx + (y + gh - hot.1) < gl;
        rgba(cr, 0xffffff, if on { 0.9 } else { 0.45 });
        cr.move_to(cx, y + gh);
        cr.line_to(cx - sx * gl, y + gh);
        cr.line_to(cx, y + gh - gl);
        cr.fill().ok();
        rgb(cr, if crate::theme::inverted() { 0x222222 } else { 0xdddddd });
        cr.set_font_size(22.0);
        cr.move_to(x + 8.0, y + 25.0);
        text::show(cr, &g.title);
    }
    if prof { bench::add(|p| p.groups += bench::ms(t)); }
    if let Some(g) = s.sel_group.and_then(|i| s.groups.get(i)) {
        let [x, y, gw, gh] = g.rect;
        rgba(cr, 0xffffff, 0.85);
        cr.set_line_width(2.0 / v.zoom);
        cr.rectangle(x, y, gw, gh);
        cr.stroke().ok();
    }

    let t = std::time::Instant::now();
    // `Comfy.LinkRenderMode` -1 hides them entirely (litegraph's Hidden).
    if s.link_mode >= 0 {
        // Links under nodes, batched by socket type so each colour is a single stroke.
        let mut by_color: Vec<(u32, Vec<((f64, f64), (f64, f64))>)> = Vec::new();
        // Native reroute dots a wire passes, with that wire's colour.
        let mut dots: Vec<((f64, f64), u32)> = Vec::new();
        for l in &s.links {
            let Some(a) = s.nodes.get(l.from) else { continue };
            let Some((pts, ids)) = s.wire(l) else { continue };
            let c = type_color(a.outputs.get(l.from_slot).map(|s| s.ty.as_str()).unwrap_or_default());
            for (k, _) in ids.iter().enumerate() {
                if !dots.iter().any(|d| d.0 == pts[k + 1]) {
                    dots.push((pts[k + 1], c));
                }
            }
            for w in pts.windows(2) {
                let (o, i) = (w[0], w[1]);
                let half = (o.0 - i.0).abs() / 2.0;
                if !visible(o.0.min(i.0) - half, o.1.min(i.1) - 30.0, (o.0 - i.0).abs() + 2.0 * half, (o.1 - i.1).abs() + 30.0) {
                    continue;
                }
                // The box of a long wire covers tiles the curve never enters.
                if (o.0 - i.0).abs() + (o.1 - i.1).abs() > 600.0
                    && !wire_points(s.link_mode, o, i).windows(2).any(|q| visible(q[0].0.min(q[1].0), q[0].1.min(q[1].1), (q[0].0 - q[1].0).abs(), (q[0].1 - q[1].1).abs()))
                {
                    continue;
                }
                match by_color.iter_mut().find(|(k, _)| *k == c) {
                    Some((_, v)) => v.push((o, i)),
                    None => by_color.push((c, vec![(o, i)])),
                }
            }
        }
        // A third of a pixel off the ideal curve is invisible under a 3 px stroke and halves the work.
        cr.save().ok();
        cr.set_tolerance(0.35);
        cr.set_antialias(gtk::cairo::Antialias::Fast);
        // Dark casing under the coloured wires keeps them readable where they cross.
        rgba(cr, 0x000000, 0.45);
        // One stroke per wire: a single path holding every wire makes cairo resolve all their
        // mutual crossings, which was half of a big workflow's frame.
        cr.set_line_width(5.0);
        for (_, wires) in &by_color {
            for &(o, i) in wires {
                link_path(cr, s.link_mode, o, i);
                cr.stroke().ok();
            }
        }
        cr.set_line_width(3.0);
        for (color, wires) in &by_color {
            rgb(cr, *color);
            for &(o, i) in wires {
                link_path(cr, s.link_mode, o, i);
                cr.stroke().ok();
            }
        }
        // Wires of selected nodes: white halo, then the type colour on top.
        if !s.sel.is_empty() {
            for l in &s.links {
                if !(s.sel.contains(&s.nodes[l.from].id) || s.nodes.get(l.to).is_some_and(|n| s.sel.contains(&n.id))) {
                    continue;
                }
                let Some((pts, _)) = s.wire(l) else { continue };
                let c = type_color(s.nodes[l.from].outputs.get(l.from_slot).map(|s| s.ty.as_str()).unwrap_or_default());
                for (w, col, al) in [(7.0, 0xffffff, 0.9), (3.5, c, 1.0)] {
                    rgba(cr, col, al);
                    cr.set_line_width(w);
                    for p in pts.windows(2) {
                        link_path(cr, s.link_mode, p[0], p[1]);
                    }
                    cr.stroke().ok();
                }
            }
        }
        cr.restore().ok();
        for &((x, y), c) in &dots {
            cr.arc(x, y, REROUTE_R * 0.8, 0.0, std::f64::consts::TAU);
            rgb(cr, c);
            cr.fill_preserve().ok();
            rgba(cr, 0x000000, 0.6);
            cr.set_line_width(1.5);
            cr.stroke().ok();
        }

        // Bypassed nodes (mode 4) forward an input to a same-type output, so the graph
        // still reads as connected without tracing the wire into the node. Under the nodes,
        // like the links — drawn later they'd show through the node bodies.
        cr.save().ok();
        rgba(cr, 0xffffff, 0.45);
        cr.set_line_width(1.5);
        cr.set_dash(&[6.0, 4.0], 0.0);
        for &i in &s.order {
            let n = &s.nodes[i];
            if n.mode != 4 || n.outputs.is_empty() {
                continue;
            }
            for (si, slot) in n.inputs.iter().enumerate() {
                if !s.links.iter().any(|l| l.to == i && l.to_slot == si) {
                    continue;
                }
                let j = n.outputs.iter().position(|o| compatible(&o.ty, &slot.ty)).unwrap_or(0);
                link_path(cr, s.link_mode, n.slot_pos(true, j), n.slot_pos(false, si));
                cr.stroke().ok();
            }
        }
        cr.set_dash(&[], 0.0);
        cr.restore().ok();

    }
    if prof { bench::add(|p| p.links += bench::ms(t)); }

    let detail = v.zoom >= DETAIL_ZOOM; // skip text when too small to read
    let connected: HashSet<(usize, usize)> = s.links.iter().map(|l| (l.to, l.to_slot)).collect();
    let mut mark: Option<(usize, std::time::Instant)> = None;
    for &i in &s.order {
        if prof {
            if let Some((j, t)) = mark.replace((i, std::time::Instant::now())) {
                bench::add(|p| { let ms = bench::ms(t); p.nodes += ms; *p.per_node.entry(s.nodes[j].id.clone()).or_default() += ms; });
            }
        }
        let n = &s.nodes[i];
        let (x, y) = n.pos;
        let (nw, nh) = (n.size.0, n.body_h());
        if !visible(x, y - TITLE_H, nw, nh + TITLE_H) { continue; }
        if let Some(l) = &n.label {
            if let Some(bg) = l.bg {
                rgb(cr, bg);
                cr.rectangle(x, y, nw, nh);
                cr.fill().ok();
            }
            if detail {
                cr.save().ok();
                cr.set_font_size(l.size);
                rgb(cr, l.color);
                for (k, line) in n.title.lines().enumerate() {
                    let tw = text::width(cr, line);
                    cr.move_to(x + l.pad + (nw - 2.0 * l.pad - tw) * l.align, y + l.pad + l.size * (k as f64 + 0.85));
                    text::show(cr, line);
                }
                cr.restore().ok();
            }
            if s.sel.contains(&n.id) {
                rgb(cr, pal.lg("NODE_BOX_OUTLINE_COLOR", 0xffffff));
                cr.set_line_width(1.0);
                cr.rectangle(x, y, nw, nh);
                cr.stroke().ok();
            }
            continue;
        }
        if let Some(out) = n.io {
            draw_io(cr, s, i, n, out, detail);
            continue;
        }
        let alpha = if n.mode == 2 { 0.4 } else { 1.0 };
        // Cheap drop shadow: one offset translucent fill (no blur).
        shaped(cr, n.shape, x + 2.0, y - TITLE_H + 4.0, nw, nh + TITLE_H, 9.0);
        rgba(cr, 0x000000, 0.3 * alpha);
        cr.fill().ok();
        shaped(cr, n.shape, x, y - TITLE_H, nw, nh + TITLE_H, 8.0);
        rgba(cr, if n.mode == 4 { 0x9a3a9a } else { n.bgcolor.unwrap_or_else(|| pal.lg("NODE_DEFAULT_BGCOLOR", 0x353535)) }, alpha);
        cr.fill_preserve().ok();
        let dragging = matches!(&s.drag, Some(Drag::Nodes { idx, .. }) if *idx == i) || s.sel.contains(&n.id);
        rgb(cr, if dragging { pal.lg("NODE_BOX_OUTLINE_COLOR", 0xffffff) } else { 0x111111 });
        cr.set_line_width(if dragging { 2.0 } else { 1.0 });
        cr.stroke().ok();

        // Title bar
        cr.save().ok();
        rgba(cr, if n.mode == 4 { 0x7a2a7a } else { n.color.unwrap_or_else(|| pal.lg("NODE_DEFAULT_COLOR", 0x333333)) }, alpha);
        // The corners are part of the path: a rounded clip means a mask per node.
        if n.flat() {
            shaped(cr, n.shape, x, y - TITLE_H, nw, nh + TITLE_H, 8.0);
        } else {
            title_path(cr, n.shape, x, y - TITLE_H, nw, TITLE_H, 8.0);
        }
        cr.fill().ok();
        if !n.flat() {
            rgba(cr, 0x000000, 0.25);
            cr.rectangle(x, y - 1.0, nw, 1.0);
            cr.fill().ok();
        }
        if !detail {
            cr.restore().ok();
            continue;
        }
        cr.set_font_size(13.0);
        rgb(cr, crate::theme::mix(pal.lg("NODE_TITLE_COLOR", 0x999999), pal.lg("NODE_SELECTED_TITLE_COLOR", 0xffffff), 0.7));
        cr.move_to(x + 28.0, y - TITLE_H / 2.0 + 5.0);
        text::show(cr, &widgets::fit(cr, &n.title, nw - 36.0));
        cr.restore().ok();
        rgb(cr, pal.lg("NODE_TITLE_COLOR", 0x999999));
        if n.reroute {
        } else if n.subgraph {
            // two stacked squares = "contains a graph"
            cr.rectangle(x + 8.0, y - TITLE_H / 2.0 - 6.0, 8.0, 8.0);
            cr.rectangle(x + 12.0, y - TITLE_H / 2.0 - 2.0, 8.0, 8.0);
            cr.set_line_width(1.5);
            cr.stroke().ok();
        } else {
            cr.arc(x + 14.0, y - TITLE_H / 2.0, 5.0, 0.0, 2.0 * PI);
            cr.fill().ok();
        }
        if s.sel.contains(&n.id) {
            rgb(cr, pal.lg("NODE_BOX_OUTLINE_COLOR", 0xffffff));
            cr.set_line_width(2.0 / v.zoom);
            shaped(cr, n.shape, x - 3.0, y - TITLE_H - 3.0, nw + 6.0, nh + TITLE_H + 6.0, 10.0);
            cr.stroke().ok();
        }
        if s.hits.contains(&n.id) {
            let cur = s.hit_cur.as_deref() == Some(n.id.as_str());
            rgb(cr, if cur { 0xff8c00 } else { 0xffd500 });
            cr.set_line_width(if cur { 5.0 } else { 3.0 } / v.zoom);
            shaped(cr, n.shape, x - 4.0, y - TITLE_H - 4.0, nw + 8.0, nh + TITLE_H + 8.0, 11.0);
            cr.stroke().ok();
        }
        if s.errors.iter().any(|e| e.0 == n.id) {
            rgb(cr, 0xe53935);
            cr.set_line_width(3.0 / v.zoom);
            shaped(cr, n.shape, x - 2.0, y - TITLE_H - 2.0, nw + 4.0, nh + TITLE_H + 4.0, 9.0);
            cr.stroke().ok();
            cr.arc(x + nw, y - TITLE_H, 9.0, 0.0, 2.0 * PI);
            cr.fill().ok();
            rgb(cr, 0xffffff);
            cr.set_font_size(13.0);
            cr.move_to(x + nw - 2.5, y - TITLE_H + 4.5);
            text::show(cr, "!");
        }
        if s.running.as_deref() == Some(n.id.as_str()) {
            rgb(cr, 0x3fc35a);
            cr.set_line_width(3.0 / v.zoom);
            shaped(cr, n.shape, x - 2.0, y - TITLE_H - 2.0, nw + 4.0, nh + TITLE_H + 4.0, 9.0);
            cr.stroke().ok();
        }
        if n.flat() { continue; }
        // Resize grip, bottom-right (litegraph paints one in the corner too).
        let (gl, sx) = (grip(v.zoom), if resize_left() { -1.0 } else { 1.0 });
        let cx = if resize_left() { x } else { x + nw };
        let hot = s.grip_node(s.view.to_canvas(s.pointer)) == Some(i);
        // Same look as the group grip, following the node's rounded corner so it never pokes out.
        let r = corner_radius(n.shape, 8.0);
        rgba(cr, 0xffffff, if hot { 0.9 } else { 0.45 });
        cr.new_path();
        cr.move_to(cx, y + nh - gl);
        cr.line_to(cx - sx * gl, y + nh);
        if r > 0.0 && gl > r {
            cr.line_to(cx - sx * r, y + nh);
            if sx > 0.0 {
                cr.arc_negative(cx - r, y + nh - r, r, 0.5 * PI, 0.0);
            } else {
                cr.arc(cx + r, y + nh - r, r, 0.5 * PI, PI);
            }
        } else if r <= 0.0 {
            cr.line_to(cx, y + nh);
        }
        cr.fill().ok();
        // "Add input" sockets are drawn after the clip so the ring stays whole.
        let mut add: Option<(f64, f64)> = None;
        let mut hot: Option<(f64, f64, u32, f64)> = None;

        // Slots
        cr.save().ok();
        clip_px(cr, x, y, nw, nh);
        cr.set_font_size(12.0);
        for (out, slots) in [(false, &n.inputs), (true, &n.outputs)] {
            for (si, slot) in slots.iter().enumerate() {
                let (px, py) = n.slot_pos(out, si);
                // Widget sockets are always visible (frontend 1.60 keeps the widget and its
                // socket side by side): a small dot on the row, a full one once wired.
                let shadowed = !out && n.widgets.iter().any(|w| w.input == Some(si));
                let faint = shadowed && !connected.contains(&(i, si));
                rgb(cr, type_color(&slot.ty));
                let bare = slot.label.is_empty() && slot.ty.is_empty();
                // Pointer in the dot's crosshairs (every socket, widget inputs included): the
                // effect is painted after the clip below so it isn't cut at the node edge.
                if s.drag.is_none() && !bare && s.hover == Some((i, out, si)) {
                    hot = Some((px, py, type_color(&slot.ty), if faint { 3.2 } else { 5.0 }));
                }
                if bare {
                    add = Some((px, py));
                } else if faint {
                    rgba(cr, type_color(&slot.ty), 0.6);
                    cr.arc(px, py, 3.2, 0.0, 2.0 * PI);
                    cr.fill().ok();
                } else if slot.list {
                    // litegraph NodeSlot GRID: 3×3 cells of 2 px, 3 px apart, scaled to our 5 px dots.
                    for gx in 0..3 {
                        for gy in 0..3 {
                            cr.rectangle(px - 5.0 + f64::from(gx) * 4.0, py - 5.0 + f64::from(gy) * 4.0, 2.6, 2.6);
                        }
                    }
                    cr.fill().ok();
                } else {
                    cr.arc(px, py, 5.0, 0.0, 2.0 * PI);
                    if slot.opt {
                        cr.new_sub_path();
                        cr.arc(px, py, 1.8, 0.0, 2.0 * PI);
                        cr.set_fill_rule(gtk::cairo::FillRule::EvenOdd);
                    }
                    cr.fill().ok();
                    cr.set_fill_rule(gtk::cairo::FillRule::Winding);
                }
                if shadowed { continue; }
                rgb(cr, pal.lg("NODE_TEXT_COLOR", 0xaaaaaa));
                let tw = text::width(cr, &slot.label);
                cr.move_to(if out { px - 12.0 - tw } else { px + 12.0 }, py + 4.0);
                text::show(cr, &slot.label);
            }
        }
        // Widget rows
        for (wi, w) in n.widgets.iter().enumerate() {
            let Some(r) = n.rows.get(wi) else { continue };
            let linked = s.widget_disabled(i, wi);
            if matches!(w.kind, WKind::Dom(_)) {
                if crate::implant::covers(&n.id, &w.label) {
                    continue; // the page draws the real element here
                }
                // Under the page's element (and instead of it below zoom 0.5 / while it catches up
                // with a pan or zoom): the saved value, never the bare widget name.
                widgets::draw_dom_fallback(cr, w, [x + r[0], y + r[1], r[2], r[3]]);
            } else if matches!(w.kind, WKind::Cloud(..)) {
                widgets::draw_cloud(cr, w, [x + r[0], y + r[1], r[2], r[3]], &s.images);
            } else {
                let scroll = s.text_scroll.get(&n.id).and_then(|m| m.get(&w.key)).copied().unwrap_or(0.0);
                widgets::draw(cr, w, [x + r[0], y + r[1], r[2], r[3]], linked, scroll);
            }
        }
        if let (Some(r), Some(key)) = (n.img_rect, n.images.first()) {
            let (rx, ry, rw, rh) = (x + r[0], y + r[1], r[2], r[3]);
            match s.images.get(key) {
                Some(Some(surf)) => {
                    let (iw, ih) = (surf.width() as f64, surf.height() as f64);
                    let k = (rw / iw).min(rh / ih);
                    cr.save().ok();
                    cr.translate(rx + (rw - iw * k) / 2.0, ry + (rh - ih * k) / 2.0);
                    cr.scale(k, k);
                    if cr.set_source_surface(surf, 0.0, 0.0).is_ok() {
                        cr.source().set_filter(gtk::cairo::Filter::Good);
                        cr.paint().ok();
                    }
                    if let Some(o) = &n.overlay {
                        if o.alpha_mask {
                            // Tint everywhere, then cut it away where the picture is opaque.
                            cr.push_group();
                            cr.set_source_rgba(214.0 / 255.0, 64.0 / 255.0, 230.0 / 255.0, 0.55);
                            cr.paint().ok();
                            cr.set_operator(gtk::cairo::Operator::DestOut);
                            cr.set_source_rgba(0.0, 0.0, 0.0, 1.0); // erase fully, not by the tint's alpha
                            cr.mask_surface(surf, 0.0, 0.0).ok();
                            cr.pop_group_to_source().ok();
                            cr.rectangle(0.0, 0.0, iw, ih);
                            cr.fill().ok();
                        }
                        draw_overlay(cr, o, &s.images, (iw, ih), k);
                    }
                    cr.restore().ok();
                }
                _ => {
                    rgb(cr, 0x2a2a2a);
                    cr.rectangle(rx, ry, rw, rh);
                    cr.fill().ok();
                }
            }
        }
        cr.restore().ok();
        if let Some((px, py, col, r)) = hot {
            // Drop any leftover path: otherwise `arc` joins it with a stray line from its current point.
            cr.new_path();
            match HOVER_FX.with(|c| c.borrow().clone()).as_str() {
                "off" => {}
                "outline" => {
                    rgba(cr, 0xffffff, 0.8);
                    cr.set_line_width(1.5);
                    cr.arc(px, py, r + 2.5, 0.0, 2.0 * PI);
                    cr.stroke().ok();
                }
                "glow" => {
                    for (g, a) in [(r * 2.4, 0.15), (r * 1.8, 0.3)] {
                        rgba(cr, col, a);
                        cr.arc(px, py, g, 0.0, 2.0 * PI);
                        cr.fill().ok();
                    }
                    rgb(cr, col);
                    cr.arc(px, py, r, 0.0, 2.0 * PI);
                    cr.fill().ok();
                }
                _ => {
                    rgb(cr, col);
                    cr.arc(px, py, r * 1.6, 0.0, 2.0 * PI);
                    cr.fill().ok();
                }
            }
        }
        if let Some((px, py)) = add {
            // Dashed ring: drag a wire here to add a parameter to the subgraph.
            rgb(cr, 0x8ad0a0);
            cr.set_line_width(1.6 / v.zoom);
            cr.set_dash(&[3.5, 3.0], 0.0);
            cr.arc(px, py, 6.5, 0.0, 2.0 * PI);
            cr.stroke().ok();
            cr.set_dash(&[], 0.0);
        }
    }
    if let Some((j, t)) = mark {
        bench::add(|p| { let ms = bench::ms(t); p.nodes += ms; *p.per_node.entry(s.nodes[j].id.clone()).or_default() += ms; });
    }

    cr.restore().ok();
}

/// Everything that moves without the scene changing, as `(screen rect, painter)` pairs handed to
/// `node`: rubber band, dragged wire with the socket ring it aims at, HUD, minimap frame, errors.
fn draw_top(s: &State, w: f64, h: f64, node: impl Fn([f64; 4], &dyn Fn(&gtk::cairo::Context))) {
    let v = s.view;
    let canvas = |cr: &gtk::cairo::Context| {
        cr.translate(v.offset.0, v.offset.1);
        cr.scale(v.zoom, v.zoom);
    };
    if let Some(Drag::Band { start, end }) = &s.drag {
        let (a, b) = (v.to_screen(*start), v.to_screen(*end));
        let r = [a.0.min(b.0), a.1.min(b.1), (a.0 - b.0).abs(), (a.1 - b.1).abs()];
        node([r[0] - 2.0, r[1] - 2.0, r[2] + 4.0, r[3] + 4.0], &|cr| {
            rgba(cr, 0x7aa2ff, 0.12);
            cr.rectangle(r[0], r[1], r[2], r[3]);
            cr.fill_preserve().ok();
            rgba(cr, 0x7aa2ff, 0.9);
            cr.set_line_width(1.0);
            cr.stroke().ok();
        });
    }

    // Wire being dragged, on top of everything (litegraph CONNECTING_LINK_COLOR).
    if let Some((d, n)) = match &s.drag {
        Some(Drag::Link(d)) => s.nodes.get(d.node).map(|n| (d, n)),
        _ => None,
    } {
        let from = match d.parent.filter(|_| d.out).and_then(|p| s.reroutes.iter().find(|r| r.id == p)) {
            Some(r) => r.pos,
            None => n.slot_pos(d.out, d.slot),
        };
        let pts = wire_points(s.link_mode, from, d.to);
        let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
        for p in pts.iter().map(|p| v.to_screen(*p)) {
            b = [b[0].min(p.0), b[1].min(p.1), b[2].max(p.0), b[3].max(p.1)];
        }
        let pad = 24.0 * v.zoom.max(1.0);
        node([b[0] - pad, b[1] - pad, b[2] - b[0] + 2.0 * pad, b[3] - b[1] + 2.0 * pad], &|cr| {
            canvas(cr);
            // Ring the socket the free end would land in (the side opposite the anchor).
            if v.zoom >= DETAIL_ZOOM {
                for n in s.nodes.iter().filter(|n| n.io.is_none() && !n.flat()) {
                    for (si, slot) in (if d.out { &n.inputs } else { &n.outputs }).iter().enumerate() {
                        let (px, py) = n.slot_pos(!d.out, si);
                        let ok = if d.out { compatible(&d.ty, &slot.ty) } else { compatible(&slot.ty, &d.ty) };
                        if ok && (px - d.to.0).hypot(py - d.to.1) <= 12.0 / v.zoom {
                            rgb(cr, 0xffffff);
                            cr.set_line_width(2.0);
                            cr.new_path();
                            cr.arc(px, py, 8.5, 0.0, 2.0 * PI);
                            cr.stroke().ok();
                        }
                    }
                }
            }
            rgb(cr, 0xaaffaa);
            cr.set_line_width(3.0);
            link_path(cr, s.link_mode, from, d.to);
            cr.stroke().ok();
        });
    }

    // HUD
    node([0.0, h - 24.0, 120.0, 24.0], &|cr| {
        cr.select_font_face("Sans", gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Normal);
        rgb(cr, 0x777777);
        cr.set_font_size(11.0);
        cr.move_to(8.0, h - 8.0);
        text::show(cr, &format!("zoom {:.0}%", v.zoom * 100.0));
    });

    if let Some((r, [k, ox, oy])) = minimap(s, w, h) {
        // The view as an accent frame over the (cached) minimap card.
        node(r, &|cr| {
            let accent = crate::theme::current().comfy("accent", 0x3584e4);
            rounded_rect(cr, r[0], r[1], r[2], r[3], 10.0);
            cr.clip();
            let (cx, cy) = (-v.offset.0 / v.zoom, -v.offset.1 / v.zoom);
            rounded_rect(cr, ox + cx * k, oy + cy * k, w / v.zoom * k, h / v.zoom * k, 3.0);
            rgba(cr, accent, 0.14);
            cr.fill_preserve().ok();
            rgb(cr, accent);
            cr.set_line_width(1.5);
            cr.stroke().ok();
        });
    }

    if let Some(b) = banner(s, w) {
        node(b, &|cr| draw_banner(cr, s, b));
    }
}

/// The minimap card without the view frame.
fn draw_minimap(cr: &gtk::cairo::Context, s: &State, w: f64, h: f64) {
    let pal = crate::theme::current();
    if let Some((r, [k, ox, oy])) = minimap(s, w, h) {
        // A floating card in the palette's menu colours: groups as tinted areas, links as hairlines,
        // nodes as rounded chips in their own colour, the view as an accent frame.
        let menu = pal.comfy("comfy-menu-bg", if pal.light { 0xf5f5f5 } else { 0x242424 });
        let accent = pal.comfy("accent", 0x3584e4);
        // Uncoloured nodes as a tone of the menu text, so they stand out on light and dark cards alike.
        let plain = crate::theme::mix(menu, pal.comfy("fg-color", if pal.light { 0x222222 } else { 0xdddddd }), 0.3);
        rgba(cr, 0x000000, 0.25);
        rounded_rect(cr, r[0] + 1.0, r[1] + 3.0, r[2], r[3], 10.0);
        cr.fill().ok();
        rgba(cr, menu, 0.92);
        rounded_rect(cr, r[0], r[1], r[2], r[3], 10.0);
        cr.fill_preserve().ok();
        cr.save().ok();
        cr.clip();
        let at = |p: (f64, f64)| (ox + p.0 * k, oy + p.1 * k);
        for g in &s.groups {
            let [x, y, gw, gh] = g.rect;
            rgba(cr, g.color.unwrap_or(0x8899aa), 0.22);
            cr.rectangle(ox + x * k, oy + y * k, gw * k, gh * k);
            cr.fill().ok();
        }
        rgba(cr, pal.lg("LINK_COLOR", 0x99aa99), 0.45);
        cr.set_line_width(0.8);
        for l in &s.links {
            let (Some(a), Some(b)) = (s.nodes.get(l.from), s.nodes.get(l.to)) else { continue };
            let (p, q) = (at(a.slot_pos(true, l.from_slot)), at(b.slot_pos(false, l.to_slot)));
            cr.move_to(p.0, p.1);
            cr.line_to(q.0, q.1);
            cr.stroke().ok(); // one by one, like the wires above
        }
        for n in &s.nodes {
            let (x, y) = at((n.pos.0, n.pos.1 - TITLE_H));
            let (nw, nh) = ((n.size.0 * k).max(2.0), ((n.body_h() + TITLE_H) * k).max(2.0));
            rgba(cr, n.bgcolor.or(n.color).unwrap_or(plain), 0.95);
            rounded_rect(cr, x, y, nw, nh, 1.5_f64.min(nw / 2.0));
            cr.fill().ok();
            rgba(cr, n.color.unwrap_or(crate::theme::mix(plain, pal.comfy("fg-color", if pal.light { 0x222222 } else { 0xdddddd }), 0.35)), 1.0);
            cr.rectangle(x, y, nw, (TITLE_H * k).max(1.0));
            cr.fill().ok();
            if s.sel.contains(&n.id) {
                rgb(cr, accent);
                cr.set_line_width(1.2);
                rounded_rect(cr, x - 0.5, y - 0.5, nw + 1.0, nh + 1.0, 2.0);
                cr.stroke().ok();
            }
        }
        cr.restore().ok();
        rgba(cr, if pal.light { 0x000000 } else { 0xffffff }, 0.12);
        cr.set_line_width(1.0);
        rounded_rect(cr, r[0] + 0.5, r[1] + 0.5, r[2] - 1.0, r[3] - 1.0, 10.0);
        cr.stroke().ok();
    }
}

fn draw_banner(cr: &gtk::cairo::Context, s: &State, b: [f64; 4]) {
    cr.select_font_face("Sans", gtk::cairo::FontSlant::Normal, gtk::cairo::FontWeight::Normal);
    rgba(cr, 0x7a1c1c, 0.92);
    cr.rectangle(b[0], b[1], b[2], b[3]);
    cr.fill().ok();
    cr.set_font_size(12.0);
    rgb(cr, 0xffffff);
    for (i, (id, msg)) in s.errors.iter().take(ERR_SHOWN).enumerate() {
        let title = s.nodes.iter().find(|n| &n.id == id).map_or(id.as_str(), |n| n.title.as_str());
        cr.move_to(b[0] + 8.0, b[1] + 2.0 + (i as f64 + 0.75) * ERR_LINE);
        text::show(cr, &widgets::fit(cr, &format!("{title}: {}", msg.lines().next().unwrap_or("")), b[2] - 44.0));
    }
    if s.errors.len() > ERR_SHOWN {
        cr.move_to(b[0] + 8.0, b[1] + 2.0 + (ERR_SHOWN as f64 + 0.75) * ERR_LINE);
        text::show(cr, &format!("+{} more", s.errors.len() - ERR_SHOWN));
    }
    cr.move_to(b[0] + b[2] - 20.0, b[1] + 2.0 + 0.75 * ERR_LINE);
    text::show(cr, "✕");
}

const ERR_LINE: f64 = 20.0;
const ERR_SHOWN: usize = 4;

/// Error banner rect (screen px).
/// Subgraph boundary: litegraph's bracket (`SubgraphInputNode.drawProtected`, mirrored for
/// outputs) and its sockets, labels in NODE_TEXT_COLOR; the trailing unnamed socket is the
/// grey "connect here for a new one" dot. Hover whitens and thickens the bracket.
fn draw_io(cr: &gtk::cairo::Context, s: &State, i: usize, n: &Node, out: bool, detail: bool) {
    let ((x, y), (w, h)) = (n.pos, n.size);
    let p = s.view.to_canvas(s.pointer);
    let hot = s.drag.is_none() && n.contains(p) || s.sel.contains(&n.id);
    rgb(cr, if hot { 0xffffff } else { 0xefefef });
    cr.set_line_width(if hot { 2.5 } else { 2.0 });
    cr.new_path();
    if out {
        cr.arc(x + IO_R, y + IO_R, IO_R, PI, 1.5 * PI);
        cr.move_to(x, y + IO_R);
        cr.line_to(x, y + h - IO_R);
        cr.new_sub_path();
        cr.arc(x + IO_R, y + h - IO_R, IO_R, 0.5 * PI, PI);
    } else {
        cr.arc(x + w - IO_R, y + IO_R, IO_R, 1.5 * PI, 2.0 * PI);
        cr.move_to(x + w, y + IO_R);
        cr.line_to(x + w, y + h - IO_R);
        cr.new_sub_path();
        cr.arc(x + w - IO_R, y + h - IO_R, IO_R, 0.0, 0.5 * PI);
    }
    cr.stroke().ok();
    cr.set_font_size(12.0);
    let slots = if out { &n.inputs } else { &n.outputs };
    for (si, slot) in slots.iter().enumerate() {
        let (px, py) = n.slot_pos(!out, si);
        let row = p.1 >= py - SLOT_H / 2.0 && p.1 < py + SLOT_H / 2.0 && n.contains(p);
        let aim = match &s.drag {
            Some(Drag::Link(d)) if d.out == out && d.node != i => (px - d.to.0).hypot(py - d.to.1) <= 12.0 / s.view.zoom,
            None => row,
            _ => false,
        };
        let empty = slot.label.is_empty() && slot.ty.is_empty();
        rgb(cr, if empty { 0x8a8a8a } else { type_color(&slot.ty) });
        cr.arc(px, py, if aim { 5.0 } else { 4.0 }, 0.0, 2.0 * PI);
        cr.fill().ok();
        if detail && !empty {
            rgb(cr, if aim { 0xffffff } else { crate::theme::current().lg("NODE_TEXT_COLOR", 0xaaaaaa) });
            let tw = text::width(cr, &slot.label);
            cr.move_to(if out { px + SLOT_H / 2.0 } else { px - SLOT_H / 2.0 - tw }, py + 4.0);
            text::show(cr, &slot.label);
        }
    }
}

fn banner(s: &State, w: f64) -> Option<[f64; 4]> {
    if s.errors.is_empty() {
        return None;
    }
    let rows = s.errors.len().min(ERR_SHOWN) + usize::from(s.errors.len() > ERR_SHOWN);
    let bw = (w - 20.0).min(600.0);
    Some([(w - bw) / 2.0, 10.0, bw, rows as f64 * ERR_LINE + 4.0])
}

thread_local! {
    static IMAGE_DRAG: Cell<bool> = const { Cell::new(true) };
}

/// `ComfyGNOME.NodeImageDrag`: dragging a node's picture takes the picture, not the node.
pub fn set_image_drag(on: bool) {
    IMAGE_DRAG.with(|c| c.set(on));
}

thread_local! {
    static MINIMAP: std::cell::Cell<bool> = const { std::cell::Cell::new(true) };
}

thread_local! {
    static GRIP_FIXED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `ComfyGNOME.ResizeGrip`: `fixed` keeps the resize corner a constant screen size at any zoom.
pub fn set_grip_fixed(on: bool) {
    GRIP_FIXED.with(|c| c.set(on));
}

/// Resize-corner leg in canvas units: scales with the canvas (litegraph) unless fixed.
fn grip(zoom: f64) -> f64 {
    if GRIP_FIXED.with(std::cell::Cell::get) { GRIP / zoom } else { GRIP }
}

thread_local! {
    static RESIZE_LEFT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// `ComfyGNOME.ResizeSide`: resize grips on the bottom-left instead of bottom-right.
/// Screen rects of the visible DOM-widget rows, `(node id, widget name, x, y, w, h, zoom)`
/// (x/y screen px, w/h canvas units), for the implant page to put the real elements on.
/// Parts of a row under a node drawn later come back as holes (screen px): the page stays
/// on and `implant::Shift` masks them out (upstream `useDomClipping`). Dropping a covered
/// row instead switched LoRA Manager's list off as soon as any neighbour touched it.
type DomRows = (Vec<(String, String, f64, f64, f64, f64)>, Vec<[f64; 4]>);
fn dom_rows(s: &State, w: f64, h: f64) -> DomRows {
    let z = s.view.zoom;
    if z < 0.5 {
        return Default::default(); // `hideOnZoom`, like the web UI
    }
    let (mut out, mut holes) = (Vec::new(), Vec::new());
    for (k, &i) in s.order.iter().enumerate() {
        let n = &s.nodes[i];
        if n.flat() {
            continue;
        }
        for (wi, wd) in n.widgets.iter().enumerate() {
            let WKind::Dom(_) = wd.kind else { continue };
            let Some(&r) = n.rows.get(wi) else { continue };
            let (x, y) = (n.pos.0 + r[0], n.pos.1 + r[1]);
            let (sx, sy) = s.view.to_screen((x, y));
            if sx > w || sy > h || sx + r[2] * z < 0.0 || sy + r[3] * z < 0.0 {
                continue;
            }
            // ponytail: holes are one mask over the whole page, so a row drawn above the
            // occluder that crosses another row's hole is cut there too; rare, fine.
            for &j in &s.order[k + 1..] {
                let o = &s.nodes[j];
                let (ox, oy, ow, oh) = (o.pos.0, o.pos.1 - TITLE_H, o.size.0, if o.flat() { TITLE_H } else { o.body_h() + TITLE_H });
                let (x1, y1, x2, y2) = (x.max(ox), y.max(oy), (x + r[2]).min(ox + ow), (y + r[3]).min(oy + oh));
                if x1 < x2 && y1 < y2 {
                    let (hx, hy) = s.view.to_screen((x1, y1));
                    holes.push([hx, hy, (x2 - x1) * z, (y2 - y1) * z]);
                }
            }
            out.push((n.id.clone(), wd.label.clone(), sx, sy, r[2], r[3]));
        }
    }
    (out, holes)
}

thread_local!(static HOVER_FX: std::cell::RefCell<String> = std::cell::RefCell::new("expand".into()));
/// `ComfyGNOME.SlotHover`: `expand`|`glow`|`outline`|`off`, the dot's look under the pointer.
pub fn set_hover_fx(m: &str) {
    HOVER_FX.with(|c| *c.borrow_mut() = if m.is_empty() { "expand".into() } else { m.into() });
}

pub fn set_resize_left(on: bool) {
    RESIZE_LEFT.with(|c| c.set(on));
}
fn resize_left() -> bool {
    RESIZE_LEFT.with(std::cell::Cell::get)
}

pub fn minimap_on() -> bool {
    MINIMAP.with(std::cell::Cell::get)
}

/// `Comfy.Minimap.Visible`.
pub fn set_minimap(on: bool) {
    MINIMAP.with(|c| c.set(on));
}

/// Minimap rect (screen px) and the canvas→screen map `[scale, ox, oy]` fitting every node.
fn minimap(s: &State, w: f64, h: f64) -> Option<([f64; 4], [f64; 3])> {
    const MW: f64 = 220.0;
    const MH: f64 = 140.0;
    if !MINIMAP.with(std::cell::Cell::get) || s.nodes.is_empty() || w < MW * 2.0 || h < MH * 2.0 {
        return None;
    }
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for n in &s.nodes {
        b = [b[0].min(n.pos.0), b[1].min(n.pos.1 - TITLE_H), b[2].max(n.pos.0 + n.size.0), b[3].max(n.pos.1 + n.body_h())];
    }
    let (bw, bh) = ((b[2] - b[0]).max(1.0), (b[3] - b[1]).max(1.0));
    let k = ((MW - 16.0) / bw).min((MH - 16.0) / bh);
    let r = [w - MW - 12.0, h - MH - 12.0, MW, MH];
    Some((r, [k, r[0] + (MW - bw * k) / 2.0 - b[0] * k, r[1] + (MH - bh * k) / 2.0 - b[1] * k]))
}

/// Centre the view on the canvas point under minimap pixel `p`.
fn mini_pan(s: &mut State, p: (f64, f64), w: f64, h: f64) {
    if let Some((_, [k, ox, oy])) = minimap(s, w, h) {
        let (cx, cy) = ((p.0 - ox) / k, (p.1 - oy) / k);
        s.view.offset = (w / 2.0 - cx * s.view.zoom, h / 2.0 - cy * s.view.zoom);
    }
}

/// Frame costs without a display (`crate::perf`): the whole view, a pan, a node drag.
#[cfg(test)]
pub(crate) fn perf_draw(label: &str, nodes: Vec<Node>, links: Vec<Link>, groups: Vec<Group>, zoom: Option<f64>) {
    let (w, h) = (1900.0, 1000.0);
    let mut s = State { nodes, links, groups, link_mode: 2, ..Default::default() };
    s.nodes.iter_mut().for_each(Node::relayout);
    s.order = (0..s.nodes.len()).collect();
    let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
    for n in &s.nodes {
        b = [b[0].min(n.pos.0), b[1].min(n.pos.1 - TITLE_H), b[2].max(n.pos.0 + n.size.0), b[3].max(n.pos.1 + n.body_h())];
    }
    let z = zoom.unwrap_or_else(|| (w / (b[2] - b[0])).min(h / (b[3] - b[1])));
    let at = s.nodes.len() / 2;
    let c = if zoom.is_some() { s.nodes[at].pos } else { ((b[0] + b[2]) / 2.0, (b[1] + b[3]) / 2.0) };
    let view = |f: usize| View { zoom: z, offset: (w / 2.0 - c.0 * z + f as f64 * 9.0, h / 2.0 - c.1 * z + f as f64 * 4.0) };
    let mut t = tiles::Tiles::default();
    let run = |name: &str, frames: usize, f: &mut dyn FnMut(usize)| {
        f(0);
        let (mut sum, mut max) = (0.0, 0.0f64);
        for i in 1..=frames {
            let t0 = std::time::Instant::now();
            f(i);
            let ms = bench::ms(t0);
            (sum, max) = (sum + ms, max.max(ms));
        }
        println!("  {label:<9} z {z:.2}  {name:<14} avg {:>6.2} ms   worst {max:>6.2} ms", sum / frames as f64);
    };
    run("full repaint", 12, &mut |i| { t.ensure(&s, i as u64 + 1, view(0), (w, h), 1.0, false); });
    run("pan", 120, &mut |i| { t.ensure(&s, 99, view(i), (w, h), 1.0, false); });
    let sh = Shared::default();
    *sh.quiet() = s;
    run("node drag", 60, &mut |i| {
        let mut s = sh.quiet();
        let mut d = s.reach(&[at]);
        s.nodes[at].pos.0 += 4.0;
        d.extend(s.reach(&[at]));
        t.damage_for_test(d);
        t.ensure(&s, 99, view(120), (w, h), 1.0, false);
        let _ = i;
    });
    assert!(t.len() < 200);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// litegraph createReroute/removeReroute: splitting a wire inserts into the chain at the
    /// clicked segment; removing re-parents what hung off it; the wire hit test sees it.
    #[test]
    fn reroute_split_and_remove() {
        let mut s = State::default();
        let mk = |id: &str, x: f64, out: bool| {
            let mut n = Node { id: id.to_owned(), pos: (x, 0.0), size: (100.0, 60.0), ..Default::default() };
            let slot = Slot { label: "x".to_owned(), ty: "INT".to_owned(), ..Default::default() };
            if out { n.outputs.push(slot) } else { n.inputs.push(slot) }
            n.relayout();
            n
        };
        s.nodes = vec![mk("a", 0.0, true), mk("b", 600.0, false)];
        s.order = vec![0, 1];
        s.links = vec![Link { from: 0, from_slot: 0, to: 1, to_slot: 0, parent: None }];
        let r1 = s.split_wire(0, None, (300.0, 0.0)).expect("r1");
        assert_eq!(s.links[0].parent, Some(r1));
        // Clicking the segment ending at r1 puts r2 between the origin and r1.
        let r2 = s.split_wire(0, Some(r1), (200.0, 0.0)).expect("r2");
        assert_eq!(crate::workflow::reroute_chain(&s.reroutes, s.links[0].parent), vec![r1, r2]);
        assert_eq!(s.hit_reroute((201.0, 1.0)), Some(r2));
        s.remove_reroute(r1);
        assert_eq!(s.links[0].parent, Some(r2));
        s.remove_reroute(r2);
        assert_eq!(s.links[0].parent, None);
    }

    /// A neighbour over half of a DOM row cuts a hole instead of switching the row off.
    #[test]
    fn dom_rows_mask_instead_of_hiding() {
        let mut s = State::default();
        s.view.zoom = 1.0;
        let mut a = Node { id: "a".to_owned(), pos: (0.0, 0.0), size: (300.0, 200.0), ..Default::default() };
        a.widgets.push(widgets::Widget::new("loras", "0", WKind::Dom(80.0), Value::Null));
        a.relayout();
        let b = Node { id: "b".to_owned(), pos: (150.0, 100.0), size: (300.0, 300.0), ..Default::default() };
        s.nodes = vec![a, b];
        s.order = vec![0, 1];
        let (rows, holes) = dom_rows(&s, 2000.0, 2000.0);
        assert_eq!(rows.len(), 1);
        assert_eq!(holes.len(), 1);
        assert!(holes[0][0] >= 150.0 && holes[0][2] > 0.0 && holes[0][3] > 0.0);
        s.order = vec![1, 0];
        let (rows, holes) = dom_rows(&s, 2000.0, 2000.0);
        assert_eq!((rows.len(), holes.len()), (1, 0));
    }

    #[test]
    fn wildcard_sockets_accept_anything() {
        assert!(compatible("*", "IMAGE"));
        assert!(compatible("IMAGE", "*"));
        assert!(compatible("MASK", "IMAGE,MASK"));
        assert!(!compatible("LATENT", "IMAGE"));
    }

    /// A widget row's dot is a socket: pulling it starts a wire, and dropping that wire on
    /// an output links the parameter (the web UI's "convert widget to input" drag).
    #[test]
    fn widget_dot_starts_a_wire_that_lands_on_an_output() {
        let mut a = Node {
            id: "a".to_owned(),
            pos: (0.0, 0.0),
            size: (200.0, 100.0),
            widgets: vec![Widget::new("text", "0", WKind::Text { multiline: true }, Value::String(String::new()))],
            ..Default::default()
        };
        a.inputs.push(Slot { label: "text".to_owned(), ty: "STRING".to_owned(), ..Default::default() });
        a.widgets[0].input = Some(0);
        a.relayout();
        let mut b = Node {
            id: "b".to_owned(),
            pos: (300.0, 0.0),
            size: (200.0, 100.0),
            outputs: vec![Slot { label: "STRING".to_owned(), ty: "STRING".to_owned(), ..Default::default() }],
            ..Default::default()
        };
        b.relayout();

        let mut s = State::default();
        s.nodes = vec![a, b];
        s.order = vec![0, 1];

        let p = s.nodes[0].slot_pos(false, 0);
        assert_eq!(s.hit_slot(p, 9.0), Some((0, false, 0)), "the dot must be grabbable");
        // Zoomed out past the detail level: the dot and the widget are not drawn, so they are dead.
        s.view.zoom = DETAIL_ZOOM / 2.0;
        assert_eq!(s.hit_slot(p, 9.0), None);
        let r = s.nodes[0].row(0);
        assert!(s.nodes[0].widget_at((r[0] + 5.0, r[1] + 5.0)).is_some() && s.widget_hit(0, (r[0] + 5.0, r[1] + 5.0)).is_none());
        s.view.zoom = 1.0;

        let mut d = LinkDrag { node: 0, slot: 0, out: false, ty: "STRING".to_owned(), to: s.nodes[1].slot_pos(true, 0), changed: false, parent: None };
        s.finish_link(&mut d, 9.0);
        assert_eq!(s.links, vec![Link { from: 1, from_slot: 0, to: 0, to_slot: 0, parent: None }]);
        assert!(d.changed);
    }

    #[test]
    fn snap_rounds_to_the_grid_and_zero_keeps_the_value() {
        assert_eq!(snap_to(37.0, 20.0), 40.0);
        assert_eq!(snap_to(37.0, 0.0), 37.0);
    }
}
