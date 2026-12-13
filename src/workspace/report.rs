// SPDX-License-Identifier: GPL-3.0-only
//! The two empty-canvas reports the LC123 pack adds to the web frontend, native:
//! - Comfy Optimization Report: the same canvas test (standing still, panning, panning zoomed
//!   out) timed on our own draw, plus what this process costs — so the numbers line up with the
//!   web report's CSV for a side-by-side comparison.
//! - System & Model Optimization Report: the LC123 backend's machine test (`/lc123/syscheck/*`),
//!   shown when the pack is installed.
//! Both export the same CSV layout as the web reports ("Section,Column 1,…", UTF-8 BOM).

use super::*;
use crate::canvas::bench::Phase;
use std::collections::HashMap;

type Rows = Vec<Vec<String>>;

/// Pack a node type comes from, by its `python_module` (as the web report does).
fn pack_of(reg: &registry::Registry, ty: &str) -> String {
    match reg.get(ty).map(|d| d.python_module.as_str()) {
        Some(m) if m.starts_with("custom_nodes.") => m["custom_nodes.".len()..].split('.').next().unwrap_or(m).to_owned(),
        Some(_) => "ComfyUI (core)".into(),
        None if ty.contains("(rgthree)") => "rgthree-comfy".into(),
        None if ty.starts_with("LC") => "ComfyUI_LC123_nodes".into(),
        None => "ComfyUI (core)".into(),
    }
}

/// CSV cell, same rules as LC123's `csvCell` (formula guard, quoting).
fn cell(v: &str) -> String {
    let mut s = v.split_whitespace().collect::<Vec<_>>().join(" ");
    if s.starts_with(['=', '+', '-', '@']) && s.parse::<f64>().is_err() {
        s.insert(0, '\'');
    }
    if s.contains([',', '"']) { format!("\"{}\"", s.replace('"', "\"\"")) } else { s }
}

fn csv(rows: &Rows) -> String {
    let width = rows.iter().map(Vec::len).max().unwrap_or(1);
    let head = std::iter::once("Section".to_owned()).chain((1..width).map(|i| format!("Column {i}")));
    let mut out = String::from("\u{feff}");
    for r in std::iter::once(head.collect::<Vec<_>>()).chain(rows.iter().cloned()) {
        out += &r.iter().map(|c| cell(c)).collect::<Vec<_>>().join(",");
        out += "\r\n";
    }
    out
}

/// Readable text of the same rows: one block per section.
fn text(rows: &Rows) -> String {
    let mut out = String::new();
    let mut sec = "";
    for r in rows {
        if r[0] != sec {
            sec = &r[0];
            out += &format!("\n{sec}\n");
        }
        out += &format!("  {}\n", r[1..].iter().filter(|c| !c.is_empty()).cloned().collect::<Vec<_>>().join("  ·  "));
    }
    out.trim_start().to_owned()
}

fn row(sec: &str, cells: &[&str]) -> Vec<String> {
    std::iter::once(sec).chain(cells.iter().copied()).map(str::to_owned).collect()
}

/// (RSS in MiB, CPU seconds used by this process so far).
fn self_usage() -> (f64, f64) {
    let rss = std::fs::read_to_string("/proc/self/status")
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("VmRSS:").and_then(|v| v.split_whitespace().next()?.parse::<f64>().ok())))
        .unwrap_or(0.0)
        / 1024.0;
    // Fields 14/15 (utime, stime) after the `(comm)` field, which may contain spaces.
    let tick = unsafe { libc::sysconf(libc::_SC_CLK_TCK) }.max(1) as f64;
    let cpu = std::fs::read_to_string("/proc/self/stat")
        .ok()
        .and_then(|s| {
            let f: Vec<&str> = s.rsplit_once(')')?.1.split_whitespace().collect();
            Some((f.get(11)?.parse::<f64>().ok()? + f.get(12)?.parse::<f64>().ok()?) / tick)
        })
        .unwrap_or(0.0);
    (rss, cpu)
}

fn stamp() -> String {
    glib::DateTime::now_local().ok().and_then(|d| d.format("%Y-%m-%d %H-%M").ok()).map(|s| s.to_string()).unwrap_or_default()
}

impl Workspace {
    /// Comfy Optimization Report: pans the canvas by itself (~7.5 s), then opens the result.
    pub(super) fn optimization_report(&self, doc: &DocRef) {
        self.sync_doc(doc);
        let canvas = doc.borrow().canvas.clone();
        self.append_log("[report] measuring the canvas for about 8 seconds — it pans by itself, the view is put back afterwards");
        let (me, d) = (self.clone(), doc.clone());
        let cpu0 = (self_usage().1, std::time::Instant::now());
        canvas.benchmark(move |phases| {
            if phases.is_empty() {
                me.append_log("[report] stopped (the canvas was hidden)");
                return;
            }
            let cpu = (self_usage().1 - cpu0.0) / cpu0.1.elapsed().as_secs_f64() * 100.0;
            let rows = me.optimization_rows(&d, &phases, cpu);
            let (me2, d2) = (me.clone(), d.clone());
            me.report_window("Comfy Optimization Report", rows, Rc::new(move || me2.optimization_report(&d2)));
        });
    }

    fn optimization_rows(&self, doc: &DocRef, phases: &[Phase], cpu: f64) -> Rows {
        let d = doc.borrow();
        let g = graph_ref(&d);
        let reg = self.registry.borrow();
        let mut rows = vec![row("Summary", &["Test", "Frames per second", "Canvas draw per frame", "Nodes", "Links", "Groups"])];
        for p in phases {
            let f = |ms: f64| format!("{:.2} ms", p.per(ms));
            rows.push(row("Summary", &[p.name, &format!("{:.0}", p.fps()), &f(p.draw), &f(p.nodes), &f(p.links), &f(p.groups)]));
        }

        // Per pack: worst phase per frame, like the web report.
        let ty_of: HashMap<&str, &str> = g.nodes.iter().map(|n| (n.id.as_str(), n.ty.as_str())).collect();
        let mut packs: HashMap<String, (usize, f64, HashMap<String, f64>)> = HashMap::new();
        for n in &g.nodes {
            packs.entry(pack_of(&reg, &n.ty)).or_default().0 += 1;
        }
        for p in phases {
            let mut per_pack: HashMap<String, f64> = HashMap::new();
            let mut per_ty: HashMap<&str, f64> = HashMap::new();
            for (id, ms) in &p.per_node {
                let Some(ty) = ty_of.get(id.as_str()) else { continue };
                *per_pack.entry(pack_of(&reg, ty)).or_default() += p.per(*ms);
                *per_ty.entry(ty).or_default() += p.per(*ms);
            }
            for (k, ms) in per_pack {
                let e = packs.entry(k).or_default();
                e.1 = e.1.max(ms);
            }
            for (ty, ms) in per_ty {
                let e = packs.entry(pack_of(&reg, ty)).or_default().2.entry(ty.to_owned()).or_default();
                *e = e.max(ms);
            }
        }
        let mut packs: Vec<_> = packs.into_iter().collect();
        packs.sort_by(|a, b| b.1 .1.total_cmp(&a.1 .1));
        rows.push(row("By pack", &["Pack", "Nodes", "Node draw ms/frame", "Slowest node types"]));
        for (k, (n, ms, tys)) in &packs {
            let mut tys: Vec<_> = tys.iter().collect();
            tys.sort_by(|a, b| b.1.total_cmp(a.1));
            let top = tys.iter().take(3).map(|(t, ms)| format!("{t} {ms:.2} ms")).collect::<Vec<_>>().join(", ");
            rows.push(row("By pack", &[k, &n.to_string(), &format!("{ms:.2}"), &top]));
        }

        // What the web report cannot show: what the frontend itself costs.
        let (rss, _) = self_usage();
        let native = self.root.native();
        let renderer = native.as_ref().and_then(|n| n.renderer()).map(|r| r.type_().name().trim_start_matches("Gsk").to_owned()).unwrap_or_default();
        let hz = native
            .as_ref()
            .and_then(|n| n.surface())
            .and_then(|s| gtk::gdk::Display::default()?.monitor_at_surface(&s))
            .map(|m| m.refresh_rate() as f64 / 1000.0)
            .unwrap_or(0.0);
        let links = g.links.len();
        rows.push(row("Comfy-GNOME", &["Frontend memory (whole app, RSS)", &format!("{rss:.0} MiB")]));
        rows.push(row("Comfy-GNOME", &["CPU while panning", &format!("{cpu:.0}% of one core")]));
        rows.push(row("Comfy-GNOME", &["Renderer", &if hz > 0.0 { format!("GTK {renderer}, display {hz:.0} Hz (frames per second cannot exceed it)") } else { format!("GTK {renderer}") }]));
        // Why fps can sit below the display rate with a small draw: GTK still has to rasterise the
        // cairo frame, upload it and composite the window; a frame that misses vsync waits a whole period.
        if let Some(p) = phases.get(1).filter(|p| p.fps() > 0.0) {
            let (frame, draw) = (1000.0 / p.fps(), p.per(p.draw));
            let budget = if hz > 0.0 { format!("; the display allows {:.1} ms", 1000.0 / hz) } else { String::new() };
            rows.push(row(
                "Comfy-GNOME",
                &["Frame time while panning", &format!("{frame:.1} ms per frame: canvas draw {draw:.1} ms, GTK upload + compositing + vsync wait {:.1} ms{budget}", (frame - draw).max(0.0))],
            ));
        }
        rows.push(row("Comfy-GNOME", &["Workflow", &format!("{} nodes, {links} links, {} groups", g.nodes.len(), g.groups.len())]));
        rows.push(row(
            "Comfy-GNOME",
            &["Not in a frame here", "Canvas-draw patches, DOM-widget clipping and CSS blur (the web report's other columns): node packs' JavaScript runs in a separate WebKit page and never draws a canvas frame."],
        ));
        rows
    }

    /// Present only when the LC123 pack (which serves `/lc123/syscheck/*`) is on the backend.
    pub(super) fn has_lc123(&self) -> bool {
        self.registry.borrow().nodes.values().any(|d| d.python_module.contains("LC123"))
    }

    /// System & Model Optimization Report (LC123 backend test, ~10 s on the server).
    pub(super) fn system_report(&self) {
        let Some(client) = self.client.borrow().clone() else { return };
        self.append_log("[report] testing this machine (about 10 seconds, on the backend)…");
        let me = self.clone();
        glib::spawn_future_local(async move {
            let r = gio::spawn_blocking(move || client.get("/lc123/syscheck/run")).await.unwrap_or_else(|_| Err("panicked".into()));
            let p = match r {
                Ok(p) if p.get("error").is_none() => p,
                Ok(p) => return me.append_log(&format!("[report] system check failed: {}", p["error"])),
                Err(e) => return me.append_log(&format!("[report] system check failed: {e}")),
            };
            let me2 = me.clone();
            me.report_window("System & Model Optimization Report", system_rows(&p), Rc::new(move || me2.system_report()));
        });
    }

    fn report_window(&self, title: &'static str, rows: Rows, again: Rc<dyn Fn()>) {
        let win = adw::Window::builder().title(title).default_width(900).default_height(640).build();
        if let Some(p) = self.root.root().and_downcast::<gtk::Window>() {
            win.set_transient_for(Some(&p));
        }
        let header = adw::HeaderBar::new();
        let run = gtk::Button::with_label("Run Again");
        let copy = gtk::Button::builder().icon_name("cg-edit-copy-symbolic").tooltip_text("Copy as CSV").build();
        let save = gtk::Button::with_label("Save CSV…");
        save.add_css_class("suggested-action");
        header.pack_start(&run);
        header.pack_end(&save);
        header.pack_end(&copy);
        let view = gtk::TextView::builder().editable(false).monospace(true).wrap_mode(gtk::WrapMode::WordChar).left_margin(18).right_margin(18).top_margin(12).bottom_margin(12).build();
        view.buffer().set_text(&text(&rows));
        let body = adw::ToolbarView::new();
        body.add_top_bar(&header);
        body.set_content(Some(&gtk::ScrolledWindow::builder().child(&view).vexpand(true).build()));
        win.set_content(Some(&body));
        let data = Rc::new(csv(&rows));
        {
            let w = win.clone();
            run.connect_clicked(move |_| {
                w.close();
                again();
            });
        }
        {
            let d = data.clone();
            copy.connect_clicked(move |b| b.clipboard().set_text(&d));
        }
        {
            let (w, me) = (win.clone(), self.clone());
            save.connect_clicked(move |_| {
                let (d, me) = (data.clone(), me.clone());
                gtk::FileDialog::builder().initial_name(format!("Comfy-GNOME {title} {}.csv", stamp())).build().save(Some(&w), gio::Cancellable::NONE, move |r| {
                    let Some(path) = r.ok().and_then(|f| f.path()) else { return };
                    match std::fs::write(&path, d.as_bytes()) {
                        Ok(()) => me.append_log(&format!("[report] saved {}", path.display())),
                        Err(e) => me.append_log(&format!("[report] saving {} failed: {e}", path.display())),
                    }
                });
            });
        }
        win.present();
    }
}

/// The parts of LC123's System report that are plain data: the machine table and the findings.
fn system_rows(p: &serde_json::Value) -> Rows {
    let s = |v: &serde_json::Value| match v {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Null => String::new(),
        v => v.to_string(),
    };
    let (g, m, t) = (&p["gpus"][0], &p["machine"], &p["tests"]);
    let join = |v: Vec<String>| v.into_iter().filter(|x| !x.is_empty()).collect::<Vec<_>>().join(", ");
    let opt = |cond: bool, f: String| if cond { f } else { String::new() };
    let mut rows = vec![row("Summary", &["Run", &format!("{} ({} s)", s(&p["when"]), s(&p["seconds"]))])];
    let machine = [
        ("Graphics card", if g["name"].is_string() { format!("{}, {} GB{}", s(&g["name"]), s(&g["vram_gb"]), opt(g["arch"].is_string(), format!(" ({})", s(&g["arch"])))) } else { "none found".into() }),
        ("Driver / PCIe", join(vec![opt(!g["driver"].is_null(), format!("driver {}", s(&g["driver"]))), opt(!g["pcie_gen"].is_null(), format!("PCIe Gen{} x{}", s(&g["pcie_gen"]), s(&g["pcie_width"])))])),
        ("System RAM / swap", format!("{} GB / {} GB", s(&m["ram_total_gb"]), s(&m["swap_total_gb"]))),
        ("CPU", s(&m["cpu"])),
        (
            "Models drive",
            p["disks"].as_array().map(|d| d.iter().map(|d| format!("{} {}{}", s(&d["drive"]), s(&d["kind"]), opt(!d["free_gb"].is_null(), format!(", {} GB free", s(&d["free_gb"]))))).collect::<Vec<_>>().join(" · ")).unwrap_or_default(),
        ),
        (
            "RAM ↔ GPU",
            if t["transfer"]["ok"] == true { format!("{} GB/s to the GPU, {} GB/s back", s(&t["transfer"]["to_gpu_gbs"]), s(&t["transfer"]["to_ram_gbs"])) } else { s(&t["transfer"]["detail"]) },
        ),
        ("Attention (one call)", join(vec![opt(!t["attention_sdpa"]["ms"].is_null(), format!("standard {} ms", s(&t["attention_sdpa"]["ms"]))), opt(!t["sageattention"]["ms"].is_null(), format!("Sage {} ms", s(&t["sageattention"]["ms"])))])),
        (
            "Software",
            join(vec![
                opt(!p["comfy"]["version"].is_null(), format!("ComfyUI {}", s(&p["comfy"]["version"]))),
                opt(!p["software"]["torch"].is_null(), format!("PyTorch {}", s(&p["software"]["torch"]))),
                opt(!p["software"]["cuda"].is_null(), format!("CUDA {}", s(&p["software"]["cuda"]))),
                opt(!p["software"]["hip"].is_null(), format!("ROCm {}", s(&p["software"]["hip"]))),
            ]),
        ),
    ];
    for (k, v) in machine {
        if !v.is_empty() {
            rows.push(row("Summary", &[k, &v]));
        }
    }
    const KINDS: [(&str, &str); 5] = [("gpu", "Graphics card"), ("memory", "Memory and storage"), ("speed", "Speed-ups (tested live on this machine)"), ("packs", "Optimizer packs"), ("setup", "ComfyUI setup")];
    let icon = |l: i64| match l { 3 => "⚠️", 2 => "✅", 1 => "💡", 0 => "ℹ️", _ => "➖" };
    let rank = |l: i64| match l { 3 => 0, 1 => 1, 2 => 2, 0 => 3, _ => 4 };
    let findings = p["findings"].as_array().cloned().unwrap_or_default();
    for (kind, title) in KINDS {
        let mut list: Vec<_> = findings.iter().filter(|f| f["kind"] == kind).collect();
        list.sort_by_key(|f| rank(f["level"].as_i64().unwrap_or(-1)));
        for f in list {
            rows.push(row(title, &[icon(f["level"].as_i64().unwrap_or(-1)), &s(&f["title"]), &s(&f["text"])]));
        }
    }
    rows
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn csv_matches_lc123_layout() {
        let rows = vec![row("Summary", &["Test", "Frames per second"]), row("By pack", &["a, b", "=1+1", "-3"])];
        let out = csv(&rows);
        assert!(out.starts_with("\u{feff}Section,Column 1,Column 2,Column 3\r\n"));
        assert!(out.contains("By pack,\"a, b\",'=1+1,-3\r\n"), "{out}");
    }

    #[test]
    fn system_rows_keep_findings_in_kind_order() {
        let p = serde_json::json!({"when": "now", "seconds": 9, "gpus": [{"name": "RTX", "vram_gb": 8}], "machine": {}, "tests": {},
            "findings": [{"kind": "setup", "level": 1, "title": "B", "text": "b"}, {"kind": "gpu", "level": 3, "title": "A", "text": "a"}]});
        let r = system_rows(&p);
        assert_eq!(r[1], row("Summary", &["Graphics card", "RTX, 8 GB"]));
        let f: Vec<_> = r.iter().filter(|r| r[0] != "Summary").map(|r| r[2].clone()).collect();
        assert_eq!(f, ["A", "B"]);
    }
}
