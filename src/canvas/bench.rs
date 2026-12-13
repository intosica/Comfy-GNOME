//! Canvas benchmark for the Comfy Optimization Report: the same three phases the LC123 web
//! report runs (standing still, panning at the current zoom, panning with the whole workflow on
//! screen), timing every frame's draw split into groups / links / nodes (per node id).

use super::{Canvas, View, TITLE_H};
use adw::{gtk, prelude::*};
use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

#[derive(Default, Clone, Debug)]
pub struct Phase {
    pub name: &'static str,
    pub secs: f64,
    pub frames: u32,
    /// Totals over the phase, in ms.
    pub draw: f64,
    pub groups: f64,
    pub links: f64,
    pub nodes: f64,
    pub per_node: HashMap<String, f64>,
}

impl Phase {
    pub fn fps(&self) -> f64 {
        self.frames as f64 / self.secs.max(1e-9)
    }
    /// Per-frame average of a phase total.
    pub fn per(&self, ms: f64) -> f64 {
        ms / f64::from(self.frames.max(1))
    }
}

thread_local! {
    static ACC: RefCell<Option<Phase>> = const { RefCell::new(None) };
}

pub(super) fn on() -> bool {
    ACC.with_borrow(Option::is_some)
}

pub(super) fn add(f: impl FnOnce(&mut Phase)) {
    ACC.with_borrow_mut(|a| {
        if let Some(p) = a {
            f(p)
        }
    });
}

/// Elapsed ms since `t`.
pub(super) fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

type Move = Box<dyn Fn(f64) -> View>;

impl Canvas {
    /// Run the three phases (~7.5 s) on the live widget, put the view back, then call `done`.
    /// Stops early (empty result) if the canvas is unmapped.
    pub fn benchmark(&self, done: impl FnOnce(Vec<Phase>) + 'static) {
        let keep = self.state.borrow().view;
        let (w, h) = (self.area.width() as f64, self.area.height() as f64);
        let mut phases: Vec<(&'static str, f64, Move)> = vec![
            ("Standing still", 1.5, Box::new(move |_| keep)),
            ("Panning at your zoom", 3.0, Box::new(move |t| View { zoom: keep.zoom, offset: (keep.offset.0 + (t * 2.2).sin() * 260.0, keep.offset.1 + (t * 1.7).cos() * 140.0) })),
        ];
        {
            let s = self.state.borrow();
            if !s.nodes.is_empty() {
                let mut b = [f64::MAX, f64::MAX, f64::MIN, f64::MIN];
                for n in &s.nodes {
                    b = [b[0].min(n.pos.0), b[1].min(n.pos.1 - TITLE_H), b[2].max(n.pos.0 + n.size.0), b[3].max(n.pos.1 + n.body_h())];
                }
                // never zooms in, like the web report
                let fit = keep.zoom.min((w / (b[2] - b[0] + 200.0)).min(h / (b[3] - b[1] + 200.0)).max(0.1));
                let c = (w / 2.0 - (b[0] + b[2]) / 2.0 * fit, h / 2.0 - (b[1] + b[3]) / 2.0 * fit);
                phases.push(("Panning zoomed out (whole workflow)", 3.0, Box::new(move |t| View { zoom: fit, offset: (c.0 + (t * 2.2).sin() * 200.0, c.1 + (t * 1.7).cos() * 120.0) })));
            }
        }
        phases.reverse(); // popped from the back
        let st = self.state.clone();
        let out = Rc::new(RefCell::new(Vec::new()));
        let done = RefCell::new(Some(done));
        let cur: RefCell<Option<(&'static str, f64, Move, Instant)>> = RefCell::new(None);
        let phases = RefCell::new(phases);
        let finish = move |st: &Rc<RefCell<super::State>>, out: &Rc<RefCell<Vec<Phase>>>| {
            ACC.with_borrow_mut(|a| *a = None);
            st.borrow_mut().view = keep;
            if let Some(f) = done.borrow_mut().take() {
                f(std::mem::take(&mut *out.borrow_mut()));
            }
        };
        self.area.add_tick_callback(move |a, _| {
            if !a.is_mapped() {
                out.borrow_mut().clear();
                finish(&st, &out);
                return gtk::glib::ControlFlow::Break;
            }
            let mut cur = cur.borrow_mut();
            if let Some((name, secs, _, t0)) = &*cur {
                let el = t0.elapsed().as_secs_f64();
                if el >= *secs {
                    let mut p = ACC.with_borrow_mut(Option::take).unwrap_or_default();
                    (p.name, p.secs) = (name, el);
                    out.borrow_mut().push(p);
                    *cur = None;
                }
            }
            if cur.is_none() {
                let Some((name, secs, mv)) = phases.borrow_mut().pop() else {
                    finish(&st, &out);
                    a.queue_draw();
                    return gtk::glib::ControlFlow::Break;
                };
                ACC.with_borrow_mut(|acc| *acc = Some(Phase::default()));
                *cur = Some((name, secs, mv, Instant::now()));
            }
            // Frames = frame-clock ticks, not draw calls: GTK may run the draw func more than once
            // per frame, which would push fps past the display rate.
            add(|p| p.frames += 1);
            let (_, _, mv, t0) = cur.as_ref().unwrap();
            st.borrow_mut().view = mv(t0.elapsed().as_secs_f64());
            a.queue_draw();
            gtk::glib::ControlFlow::Continue
        });
    }
}
