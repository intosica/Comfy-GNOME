// SPDX-License-Identifier: GPL-3.0-only
//! Timings of the UI thread's hot paths on real workflows (`CG_PERF_SESSION=<session.json>`,
//! any saved session): `cargo test --release perf -- --ignored --nocapture`.

use crate::{canvas, graph_view, registry::Registry, workflow::Workflow};
use serde_json::{json, Value};
use std::time::Instant;

/// `/object_info` rebuilt from the sockets the workflows themselves save, so no backend is needed.
fn registry(wfs: &[Workflow]) -> Registry {
    let mut info = serde_json::Map::new();
    for wf in wfs {
        for g in std::iter::once(&wf.root).chain(wf.subgraphs.values().map(|s| &s.graph)) {
            for n in g.nodes.iter().filter(|n| !wf.subgraphs.contains_key(&n.ty)) {
                let mut req = serde_json::Map::new();
                for i in &n.inputs {
                    let spec = if i.ty == "COMBO" { json!([["a", "b"]]) } else if i.ty == "STRING" { json!(["STRING", {"multiline": true}]) } else { json!([i.ty]) };
                    req.insert(i.name.clone(), spec);
                }
                let out: Vec<Value> = n.outputs.iter().map(|o| Value::from(o.ty.clone())).collect();
                info.insert(n.ty.clone(), json!({"input": {"required": req}, "output": out, "category": "x", "python_module": "nodes"}));
            }
        }
    }
    Registry::from_object_info(&Value::Object(info))
}

fn time(label: &str, n: u32, mut f: impl FnMut()) {
    f(); // warm the text caches, like a running app
    let t = Instant::now();
    (0..n).for_each(|_| f());
    println!("{label:<44} {:>8.2} ms", t.elapsed().as_secs_f64() * 1000.0 / f64::from(n));
}

#[test]
#[ignore = "timing, needs CG_PERF_SESSION"]
fn perf() {
    let text = std::fs::read_to_string(std::env::var("CG_PERF_SESSION").expect("CG_PERF_SESSION")).unwrap();
    let v: Value = serde_json::from_str(&text).unwrap();
    let mut wfs: Vec<Workflow> = v["tabs"].as_array().unwrap().iter().filter_map(|t| Workflow::from_json(t["workflow"].clone()).ok()).collect();
    if let Ok(p) = std::env::var("CG_PERF_WF") {
        wfs.push(Workflow::from_str(&std::fs::read_to_string(p).unwrap()).unwrap());
    }
    let reg = registry(&wfs);
    println!("{} workflows", wfs.len());
    time("to_json + to_string, every tab", 5, || {
        std::hint::black_box(wfs.iter().map(|w| w.to_json().to_string().len()).sum::<usize>());
    });
    wfs.sort_by_key(|w| w.root.nodes.len());
    let wf = wfs.last().unwrap();
    println!("biggest: {} nodes, {} links", wf.root.nodes.len(), wf.root.links.len());
    time("undo snapshot (to_json), biggest", 20, || {
        std::hint::black_box(wf.to_json());
    });
    time("scene(), biggest", 20, || {
        std::hint::black_box(graph_view::scene(wf, &wf.root, None, &reg));
    });
    for (label, zoom) in [("fit", None), ("zoom 0.6", Some(0.6)), ("zoom 1.0", Some(1.0))] {
        let (n, l, g) = graph_view::scene(wf, &wf.root, None, &reg);
        canvas::perf_draw(label, n, l, g, zoom);
    }
}

/// Node search per keystroke with as many types as a big install has (no files needed).
#[test]
#[ignore = "timing"]
fn perf_search() {
    let words = ["Load", "Image", "Sampler", "Latent", "Upscale", "Model", "Mask", "Text", "Video", "Prompt", "Switch", "Blend"];
    let mut info = serde_json::Map::new();
    for i in 0..4800usize {
        let n = format!("{}{}{}{i}", words[i % 12], words[(i / 12) % 12], words[(i / 144) % 12]);
        info.insert(n, json!({"input": {"required": {"image": ["IMAGE"], "x": ["INT", {}]}}, "output": ["IMAGE"], "category": format!("c{}/d{}", i % 90, i % 7), "python_module": "custom_nodes.x"}));
    }
    let info = Value::Object(info);
    time("Registry::from_object_info, 4800 types", 3, || {
        std::hint::black_box(Registry::from_object_info(&info));
    });
    let reg = Registry::from_object_info(&info);
    for q in ["i", "int8", "load image", "upscale model latent"] {
        time(&format!("search {q:?}"), 5, || {
            std::hint::black_box(crate::nodesearch::search_results(&reg, q, &[]));
        });
    }
}
