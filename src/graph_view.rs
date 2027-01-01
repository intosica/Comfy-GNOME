// SPDX-License-Identifier: GPL-3.0-only
//! Workflow graph → canvas scene (nodes, links, groups).
//!
//! Positions and sizes come straight from the file (litegraph coordinates).
//! Widgets are built per node from the registry (`build_widgets`); edits are written
//! back by the workspace using the widget keys defined there.

use crate::api;
use crate::canvas::widgets::{WKind, Widget};
use crate::canvas::{self, Group, Link, Node, Slot, parse_color};
use crate::prompt::{self, Role, WSlot};
use crate::registry::{Input, Kind, Registry};
use crate::workflow::{self, Graph, SUBGRAPH_INPUT_ID, SUBGRAPH_OUTPUT_ID, Subgraph, SubgraphIo, Workflow};
use serde_json::{json, Value};
use std::collections::HashMap;

fn socket(io: &[SubgraphIo]) -> Vec<Slot> {
    io.iter().map(|i| Slot { label: i.name.clone(), ty: i.ty.clone(), ..Default::default() }).collect()
}

/// Canvas widget kind for a registry input (what the web frontend would draw).
fn kind_of(i: &Input, role: Role) -> WKind {
    match role {
        Role::Control => return WKind::Combo(["fixed", "increment", "decrement", "randomize"].map(String::from).to_vec()),
        Role::Upload => return WKind::Button,
        Role::Value => {}
    }
    let num = |k: &str, d: f64| i.opts[k].as_f64().unwrap_or(d);
    match &i.kind {
        Kind::Int => WKind::Int { min: num("min", -1e15), max: num("max", 1e15), step: num("step", 1.0).max(1.0) },
        Kind::Float => {
            let step = num("step", 0.1);
            let prec = i.opts["round"].as_f64().filter(|r| *r > 0.0).map(|r| -r.log10().floor()).unwrap_or(-step.log10().floor()).clamp(1.0, 6.0) as usize;
            WKind::Float { min: num("min", -1e15), max: num("max", 1e15), step, prec }
        }
        Kind::Boolean => WKind::Bool,
        Kind::Combo(o) => WKind::Combo(o.clone()),
        Kind::String => WKind::Text { multiline: i.opts["multiline"].as_bool().unwrap_or(false) },
        _ => WKind::ReadOnly,
    }
}

fn slot_widget(s: &WSlot, key: String) -> Widget {
    let (label, value) = match s.role {
        Role::Control => ("control_after_generate", if s.value.is_null() { Value::from("randomize") } else { s.value.clone() }),
        Role::Upload => ("choose file to upload", Value::Null),
        Role::Value => (s.name.as_str(), s.value.clone()),
    };
    let key = if s.role == Role::Upload { format!("upload:{}", s.idx) } else { key };
    let mut w = Widget::new(label, key, kind_of(&s.input, s.role), value);
    w.advanced = truthy_opt(&s.input, "advanced");
    w.default = s.default.clone();
    w.tip = s.input.opts["tooltip"].as_str().unwrap_or_default().to_owned();
    w
}

/// Display name of a node as the web frontend titles it (custom title, subgraph name,
/// registry display name, else the type).
pub(crate) fn node_label(wf: &Workflow, reg: &Registry, n: &workflow::Node) -> String {
    n.title
        .clone()
        .filter(|t| !t.is_empty())
        .or_else(|| wf.subgraphs.get(&n.ty).map(|s| s.name.clone()))
        .or_else(|| reg.get(&n.ty).map(|d| d.display_name.clone()).filter(|d| !d.is_empty()))
        .unwrap_or_else(|| n.ty.clone())
}

/// Option list of the first `LoraLoader.lora_name` combo (feeds rgthree Power Lora rows).
fn loras(reg: &Registry) -> Vec<String> {
    reg.get("LoraLoader")
        .and_then(|d| d.inputs.iter().find(|i| i.name == "lora_name"))
        .map(|i| match &i.kind {
            Kind::Combo(o) => o.clone(),
            _ => Vec::new(),
        })
        .unwrap_or_default()
}

/// Indices of the groups a rgthree "Fast Groups …" node lists, in its sort order.
pub fn fast_groups(graph: &Graph, node: &workflow::Node) -> Vec<usize> {
    let p = &node.properties;
    let re = p["matchTitle"].as_str().filter(|t| !t.is_empty()).and_then(|t| regex::RegexBuilder::new(t).case_insensitive(true).build().ok());
    let mut idx: Vec<usize> = (0..graph.groups.len())
        .filter(|&i| re.as_ref().is_none_or(|r| r.is_match(&graph.groups[i].title)))
        .collect();
    match p["sort"].as_str() {
        Some("alphanumeric") => idx.sort_by(|&a, &b| graph.groups[a].title.cmp(&graph.groups[b].title)),
        // "position": top-to-bottom then left-to-right
        _ => idx.sort_by(|&a, &b| {
            let (ga, gb) = (graph.groups[a].bounding, graph.groups[b].bounding);
            (ga[1], ga[0]).partial_cmp(&(gb[1], gb[0])).unwrap_or(std::cmp::Ordering::Equal)
        }),
    }
    idx
}

/// Indices of the nodes whose centre lies inside group `gi`.
pub fn group_members(graph: &Graph, gi: usize) -> Vec<usize> {
    let [x, y, w, h] = graph.groups[gi].bounding;
    graph
        .nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| {
            let (cx, cy) = (n.pos.0 + n.size.0 / 2.0, n.pos.1 + n.size.1 / 2.0 - 15.0);
            cx >= x && cx <= x + w && cy >= y && cy <= y + h
        })
        .map(|(i, _)| i)
        .collect()
}

/// `a/b/c.png [output]` → `/view` query for a LoadImage-style value.
pub(crate) fn image_query(v: &str) -> String {
    let (path, kind) = match v.rsplit_once(" [") {
        Some((p, k)) if k.ends_with(']') => (p, &k[..k.len() - 1]),
        _ => (v, "input"),
    };
    let (sub, name) = path.rsplit_once('/').unwrap_or(("", path));
    api::OutputImage { filename: name.into(), subfolder: sub.into(), kind: kind.into() }.query()
}

/// pysssss ShowText stores its boxes as a list of lists of lines; one box per string.
fn show_lines(vals: &Value) -> Vec<String> {
    let mut out = Vec::new();
    for v in vals.as_array().into_iter().flatten() {
        match v {
            Value::String(s) => out.push(s.clone()),
            Value::Array(a) => out.extend(a.iter().filter_map(Value::as_str).map(str::to_owned)),
            _ => {}
        }
    }
    out
}

/// `<lora:NAME:STRENGTH>` tags of a LoRA Manager prompt, in order.
fn lm_tags(text: &str) -> Vec<(String, f64)> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(at) = rest.find("<lora:") {
        let Some(end) = rest[at..].find('>') else { break };
        let body = &rest[at + 6..at + end];
        let (name, strength) = match body.rsplit_once(':') {
            Some((n, s)) => (n, s.trim().parse::<f64>().unwrap_or(1.0)),
            None => (body, 1.0),
        };
        out.push((name.trim().to_owned(), strength));
        rest = &rest[at + end + 1..];
    }
    out
}

/// Lora Manager stores its hidden widgets in `properties.__lm_widget_ids`, in the same
/// order as `widgets_values`. Reading the indices from there (rather than hard-coding
/// 1/2) makes the text↔rows sync work for every Lora Manager loader, including ones
/// whose optional inputs shift the widget order.
fn lm_indices(n: &workflow::Node) -> Option<(usize, usize)> {
    if let Some(ids) = n.properties.get("__lm_widget_ids").and_then(Value::as_array) {
        let pos = |name: &str| ids.iter().position(|v| v.as_str() == Some(name));
        if let (Some(t), Some(l)) = (pos("text"), pos("loras")) {
            return Some((t, l));
        }
    }
    // Older saves have no id map, but still carry the same three widgets.
    let three = n.widgets_values.as_array().is_some_and(|a| a.len() >= 3);
    (three && n.inputs.iter().any(|i| i.ty == "AUTOCOMPLETE_TEXT_LORAS")).then_some((1, 2))
}

fn lm_name(e: &Value) -> &str {
    e["name"].as_str().or_else(|| e["lora"].as_str()).unwrap_or("")
}

/// Merge the tags currently in the prompt into the stored row array, keeping every
/// surviving row's `active`/`expanded`/`clipStrength` flags. Tags removed from the
/// prompt disappear from the array (and therefore from execution), exactly like
/// LoraManager's `mergeLoras`.
fn lm_merge_entries(text: &str, existing: &[Value]) -> Vec<Value> {
    let mut pool: Vec<Value> = existing.iter().filter(|e| !lm_name(e).is_empty()).cloned().collect();
    let mut out = Vec::new();
    for (name, strength) in lm_tags(text) {
        let at = pool.iter().position(|e| lm_name(e) == name);
        let mut e = match at {
            Some(i) => pool.remove(i),
            None => json!({"name": name, "strength": strength, "clipStrength": strength, "active": true, "expanded": false}),
        };
        e["name"] = json!(name);
        e["strength"] = json!(strength);
        if e.get("active").is_none() {
            e["active"] = json!(true);
        }
        out.push(e);
    }
    out
}

/// Rewrite the prompt's `<lora:…>` tags from the row array (LoraManager's
/// `applyLoraValuesToText`): tags whose row was removed disappear, strengths follow the
/// rows, and rows added by the picker are appended. Inactive rows keep their tag.
fn lm_text_apply(entries: &[Value], text: &str) -> String {
    let mut used = vec![false; entries.len()];
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find("<lora:") {
        let Some(end) = rest[at..].find('>') else { break };
        let body = &rest[at + 6..at + end];
        let name = body.rsplit_once(':').map(|(n, _)| n).unwrap_or(body).trim();
        out.push_str(&rest[..at]);
        if let Some(i) = entries.iter().enumerate().position(|(i, e)| !used[i] && lm_name(e) == name) {
            used[i] = true;
            out.push_str(&format!("<lora:{}:{:.2}>", lm_name(&entries[i]), entries[i]["strength"].as_f64().unwrap_or(1.0)));
        }
        // else: the row is gone, so the tag goes with it.
        rest = &rest[at + end + 1..];
    }
    out.push_str(rest);
    for (i, e) in entries.iter().enumerate() {
        if !used[i] {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            out.push_str(&format!("<lora:{}:{:.2}>", lm_name(e), e["strength"].as_f64().unwrap_or(1.0)));
        }
    }
    // Do not leave a run of spaces where a deleted tag used to sit.
    while out.contains("  ") {
        out = out.replace("  ", " ");
    }
    out.trim().to_owned()
}

/// Rows currently stored on a Lora Manager loader. Older files keep the tags only;
/// derive rows from the prompt so the first toggle/edit can populate the hidden array.
fn lm_entries(n: &workflow::Node) -> Vec<Value> {
    let Some((ti, li)) = lm_indices(n) else { return Vec::new() };
    let arr = n.widgets_values.get(li).and_then(Value::as_array).cloned().unwrap_or_default();
    if !arr.is_empty() {
        return arr;
    }
    let text = n.widgets_values.get(ti).and_then(Value::as_str).unwrap_or_default();
    lm_merge_entries(text, &[])
}

fn lm_store(n: &mut workflow::Node, entries: &[Value], text: Option<String>) {
    let Some((ti, li)) = lm_indices(n) else { return };
    set_at(&mut n.widgets_values, li, Value::Array(entries.to_vec()));
    if let Some(t) = text {
        set_at(&mut n.widgets_values, ti, json!(t));
    }
}

/// One LoRA row, normalised across loader kinds (Power Lora Loader, Lora Manager).
#[derive(Clone, Debug, PartialEq)]
pub struct LoraRow {
    pub name: String,
    pub strength: f64,
    pub clip: Option<f64>,
    pub on: bool,
}

/// The rows of a row-based LoRA loader; `None` for any other node.
pub fn lora_rows(n: &workflow::Node) -> Option<Vec<LoraRow>> {
    let f = |e: &Value, k: &str| e.get(k).and_then(Value::as_f64);
    if n.ty == "Power Lora Loader (rgthree)" {
        let a = n.widgets_values.as_array()?;
        return Some(
            a.iter()
                .filter(|v| v.get("lora").is_some())
                .map(|e| LoraRow { name: lm_name(e).to_owned(), strength: f(e, "strength").unwrap_or(1.0), clip: f(e, "strengthTwo"), on: e["on"].as_bool().unwrap_or(true) })
                .collect(),
        );
    }
    lm_indices(n)?;
    Some(
        lm_entries(n)
            .iter()
            .filter(|e| !lm_name(e).is_empty())
            .map(|e| LoraRow { name: lm_name(e).to_owned(), strength: f(e, "strength").unwrap_or(1.0), clip: f(e, "clipStrength"), on: e["active"].as_bool().unwrap_or(true) })
            .collect(),
    )
}

/// Replace the rows of a row-based LoRA loader (false when `n` isn't one). Lora Manager
/// gets its prompt tags rewritten too, so text and rows stay one truth.
pub fn set_lora_rows(n: &mut workflow::Node, rows: &[LoraRow]) -> bool {
    if n.ty == "Power Lora Loader (rgthree)" {
        let Value::Array(a) = &mut n.widgets_values else { return false };
        // Rows sit after the header; keep dividers/header/button where they are.
        let at = a.iter().position(|v| v.get("lora").is_some()).unwrap_or_else(|| {
            a.iter().rposition(|v| v.as_object().is_some_and(|o| !o.contains_key("lora") && !o.contains_key("type"))).filter(|&i| i > 1).unwrap_or(a.len())
        });
        a.retain(|v| v.get("lora").is_none());
        let at = at.min(a.len());
        for (k, r) in rows.iter().enumerate() {
            a.insert(at + k, json!({"on": r.on, "lora": r.name, "strength": r.strength, "strengthTwo": r.clip}));
        }
        return true;
    }
    let Some((ti, _)) = lm_indices(n) else { return false };
    let entries: Vec<Value> = rows
        .iter()
        .map(|r| json!({"name": r.name, "strength": r.strength, "clipStrength": r.clip.unwrap_or(r.strength), "active": r.on, "expanded": false}))
        .collect();
    // Drop every old tag, then append the new rows' tags.
    let text = n.widgets_values.get(ti).and_then(Value::as_str).unwrap_or_default();
    let text = lm_text_apply(&entries, &lm_text_apply(&[], text));
    lm_store(n, &entries, Some(text));
    true
}

/// Editable widgets for one node (empty when nothing is known about it).
pub fn build_widgets(wf: &Workflow, graph: &Graph, n: &workflow::Node, reg: &Registry, images: &mut Vec<String>) -> Vec<Widget> {
    let shadow = |w: &mut Widget, name: &str| w.input = n.inputs.iter().position(|i| i.widget.as_deref() == Some(name));
    let vals = n.widgets_values.as_array();
    match n.ty.as_str() {
        "Note" | "MarkdownNote" => {
            return vals.and_then(|v| v.first()).map(|v| vec![Widget::new("note", "0", WKind::Text { multiline: true }, v.clone())]).unwrap_or_default();
        }
        ty if crate::erenodes::is_ere(ty) && ty != "ErePromptMultiline" => {
            use crate::canvas::widgets::CloudMode;
            let dim = |k: &str| n.properties[k].as_f64().filter(|&v| v >= 20.0).unwrap_or(100.0);
            let mode = match ty {
                "ErePromptGallery" => CloudMode::Gallery(dim("_tagImageWidth"), dim("_tagImageHeight")),
                "ErePromptToggle" => CloudMode::Toggle,
                "ErePromptMultiSelect" => CloudMode::Select { random: false },
                "ErePromptRandomizer" => CloudMode::Select { random: true },
                _ => CloudMode::Cloud,
            };
            let mut w = Widget::new("tags", "ere", WKind::Cloud(mode), crate::erenodes::tags(&n.properties));
            w.structural = true;
            return vec![w];
        }
        "ShowText|pysssss" | "PreviewAny" => {
            // The web UI swaps the widget for one read-only box per text the node received;
            // the file keeps that as a list of lists.
            let mut out = Vec::new();
            for (i, line) in show_lines(&n.widgets_values).into_iter().enumerate() {
                out.push(Widget::new("text", format!("show:{i}"), WKind::Text { multiline: true }, Value::String(line)));
            }
            if out.is_empty() {
                out.push(Widget::new("text", "show:0", WKind::Text { multiline: true }, Value::String(String::new())));
            }
            return out;
        }
        _ if lm_indices(n).is_some() => {
            // Lora Manager keeps two sources of truth: the prompt text and a hidden
            // `loras` widget array. The array is what the Python loader executes
            // (`load_loras` ignores `text`), so rows are built from it and every edit
            // writes both sides.
            let (ti, _) = lm_indices(n).unwrap();
            let opts = loras(reg);
            let text = n.widgets_values.get(ti).and_then(Value::as_str).unwrap_or_default();
            let mut prompt = Widget::new("prompt", ti.to_string(), WKind::Text { multiline: true }, Value::String(text.to_owned()));
            prompt.structural = true; // a committed prompt adds/removes rows below it
            let mut out = vec![prompt];
            for (i, e) in lm_entries(n).iter().enumerate() {
                let name = lm_name(e).to_owned();
                if name.is_empty() {
                    continue;
                }
                let on = e["active"].as_bool().unwrap_or(false);
                let strength = e["strength"].as_f64().unwrap_or(1.0);
                let mut w = Widget::new("lora", format!("lm:{i}"), WKind::Lora(opts.clone()), json!({ "on": on, "lora": name, "strength": strength }));
                w.structural = true; // removing/adding a row re-numbers the rest
                out.push(w);
            }
            let mut add = Widget::new("➕ Add LoRA", "lm+", WKind::Button, Value::Null);
            add.structural = true;
            out.push(add);
            return out;
        }
        "ImageBBoxLayout" if bbox_slots(n, reg).is_some() => return bbox_widgets(n, reg, images),
        "Power Lora Loader (rgthree)" => {
            let opts = loras(reg);
            let mut out = vec![Widget::new("Loras", "header", WKind::Label, Value::Null)];
            for (i, v) in vals.into_iter().flatten().enumerate().filter(|(_, v)| v.get("lora").is_some()) {
                let mut w = Widget::new("lora", format!("lora:{i}"), WKind::Lora(opts.clone()), v.clone());
                w.structural = true; // removing a row re-numbers the rest
                out.push(w);
            }
            let mut add = Widget::new("➕ Add Lora", "lora+", WKind::Button, Value::Null);
            add.structural = true;
            out.push(add);
            return out;
        }
        ty if ty == crate::dasiwa::SEED_CONTROL => {
            // Mode + dice instead of the raw state string; `seed` only mirrors `seed_value`.
            let Some(def) = reg.get(ty) else { return Vec::new() };
            let mut out = Vec::new();
            for s in prompt::widget_slots(n, def) {
                if s.name == "seed" {
                    continue;
                }
                let mut w = if s.name == "seed_control_state" {
                    Widget::new("seed mode", s.idx.to_string(), WKind::Seed, s.value.clone())
                } else {
                    slot_widget(&s, s.idx.to_string())
                };
                shadow(&mut w, &s.name);
                out.push(w);
            }
            return out;
        }
        ty if ty == crate::dasiwa::LTX2_LORA => {
            // `stack_data` is a hidden JSON string in the web UI; show the rows instead.
            let Some(def) = reg.get(ty) else { return Vec::new() };
            let opts = loras(reg);
            let rows = crate::dasiwa::stack_rows(&n.widgets_values);
            let mut out = Vec::new();
            for s in prompt::widget_slots(n, def) {
                if s.name == "stack_data" {
                    for (i, row) in rows.iter().enumerate() {
                        let mut w = Widget::new("lora", format!("stack:{i}"), WKind::Lora(opts.clone()), row.clone());
                        w.structural = true;
                        out.push(w);
                    }
                    let mut add = Widget::new("➕ Add LoRA", "stack+", WKind::Button, Value::Null);
                    add.structural = true;
                    out.push(add);
                    continue;
                }
                let mut w = slot_widget(&s, s.idx.to_string());
                shadow(&mut w, &s.name);
                out.push(w);
            }
            return out;
        }
        "Fast Groups Bypasser (rgthree)" | "Fast Groups Muter (rgthree)" => {
            return fast_groups(graph, n)
                .into_iter()
                .map(|gi| {
                    let active = group_members(graph, gi).iter().any(|&k| graph.nodes[k].mode == 0);
                    let mut w = Widget::new(&graph.groups[gi].title, format!("group:{gi}"), WKind::Bool, Value::Bool(active));
                    w.structural = true; // flips other nodes' modes
                    w
                })
                .collect();
        }
        _ => {}
    }

    if let Some(sg) = wf.subgraphs.get(&n.ty) {
        // Promoted widgets as the 1.60 frontend stores them: the instance input socket
        // shadows an inner node widget (`{"widget": {"name": …}}`) and its value sits in
        // `widgets_values` at the input's widget position.
        let mut rows = Vec::new();
        let mut promoted: Vec<(String, String)> = Vec::new();
        let mut modern: Vec<(String, String)> = Vec::new();
        let mut at = 0;
        for (i, inp) in n.inputs.iter().enumerate() {
            let Some(widget) = inp.widget.as_deref() else { continue };
            let vi = at;
            at += 1;
            let Some(io) = sg.inputs.iter().find(|s| s.name == inp.name) else { continue };
            let Some(l) = sg.graph.links.values().find(|l| io.link_ids.contains(&l.id)) else { continue };
            let Some(inner) = sg.graph.node(&l.target_id) else { continue };
            promoted.push((inner.id.clone(), widget.to_owned()));
            modern.push((inner.id.clone(), widget.to_owned()));
            if inp.link.is_some() {
                continue; // wired on the instance: the value is ignored, the socket shows it
            }
            let Some(def) = reg.get(&inner.ty) else { continue };
            let slots = prompt::widget_slots(inner, def);
            let found = if widget == "control_after_generate" {
                slots.iter().find(|s| s.role == Role::Control)
            } else {
                slots.iter().find(|s| s.role == Role::Value && s.name == widget)
            };
            let Some(s) = found else { continue };
            let mut w = slot_widget(s, format!("w:{vi}"));
            w.label = inp.label.clone().filter(|l| !l.is_empty()).unwrap_or_else(|| inp.name.clone());
            w.input = Some(i);
            w.source = node_label(wf, reg, inner);
            if let Some(v) = vals.and_then(|a| a.get(vi)).filter(|v| !v.is_null()) {
                w.value = v.clone();
            }
            rows.push(w);
        }
        // Older subgraphs: promoted widgets listed in properties.proxyWidgets (rgthree
        // style). Keep them alongside modern inputs: promotion on such a file appends
        // sockets while the stored proxy list still names the same widgets.
        for p in n.properties["proxyWidgets"].as_array().into_iter().flatten() {
            let (Some(inner_id), Some(name)) = (p[0].as_str(), p[1].as_str()) else { continue };
            // The same widget may be listed both as a modern input and a proxy (the file
            // was promoted in 1.60 and later opened in an older frontend, or vice versa).
            if modern.iter().any(|(id, w)| id == inner_id && w == name) {
                continue;
            }
            promoted.push((inner_id.to_owned(), name.to_owned()));
            let Some(inner) = sg.graph.node(inner_id) else { continue };
            let Some(def) = reg.get(&inner.ty) else { continue };
            let slots = prompt::widget_slots(inner, def);
            let found = if name == "control_after_generate" {
                slots.iter().find(|s| s.role == Role::Control)
            } else {
                slots.iter().find(|s| s.role == Role::Value && s.name == name)
            };
            if let Some(s) = found {
                let mut w = slot_widget(s, format!("p:{inner_id}:{}", s.idx));
                shadow(&mut w, name);
                let shown = w.input.and_then(|i| n.inputs.get(i)).and_then(|i| i.label.clone());
                w.label = shown.filter(|l| !l.is_empty()).unwrap_or_else(|| name.to_owned());
                w.source = node_label(wf, reg, inner);
                rows.push(w);
            }
        }
        if !rows.is_empty() {
            return rows;
        }
    }

    let Some(def) = reg.get(&n.ty) else {
        // Node class not installed on the server: still let plain string values be edited.
        return vals
            .into_iter()
            .flatten()
            .enumerate()
            .filter_map(|(i, v)| v.as_str().map(|t| Widget::new("text", i.to_string(), WKind::Text { multiline: t.len() > 40 || t.contains('\n') || n.ty.to_lowercase().contains("multiline") }, v.clone())))
            .collect();
    };
    if vals.is_none() {
        // Object-style / extension layouts: show values, don't edit.
        return prompt::widget_map(n, def).into_iter().map(|(k, v)| Widget::new(&k, k.clone(), WKind::ReadOnly, v)).collect();
    }
    let mut out = Vec::new();
    let slots = prompt::widget_slots(n, def);
    // Picker combos (easy wildcards / easy prompt / …): a STRING widget to append to.
    let text_idx = slots
        .iter()
        .filter(|s| s.role == Role::Value && matches!(s.input.kind, Kind::String))
        .min_by_key(|s| s.name != "text")
        .map(|s| s.idx);
    for s in slots {
        let mut w = slot_widget(&s, s.idx.to_string());
        if let (Some(t), Some(ph)) = (text_idx, picker_placeholder(&s.input)) {
            // A pick rewrites the text widget and snaps back: re-render from the model.
            w.key = format!("pick:{}:{t}:{ph}", s.idx);
            w.structural = true;
        }
        if s.role == Role::Value {
            shadow(&mut w, &s.name);
            if matches!(s.input.kind, Kind::Custom(_) | Kind::DynCombo(_)) {
                w.kind = WKind::ReadOnly;
            }
            if truthy_opt(&s.input, "image_upload") {
                w.structural = true; // preview follows the value
                if let Some(v) = s.value.as_str().filter(|v| !v.is_empty()) {
                    images.push(image_query(v));
                }
            }
        }
        out.push(w);
    }
    apply_options(n, &mut out);
    out
}

thread_local!(static LM_PAGE: std::cell::Cell<bool> = const { std::cell::Cell::new(true) });

/// LoRA Manager rows: the extension's own editor in the node (default, like native ComfyUI)
/// or Comfy-GNOME's plain canvas list.
pub fn set_lm_page(on: bool) {
    LM_PAGE.with(|c| c.set(on));
}

/// On the canvas, an extension's DOM widgets replace our stand-in rows for them: the implant
/// page draws the real element (LoRA Manager's row editor, trigger-word tags …) on a row of
/// its min height. Same name → same row; LoRA Manager's `loras` also covers our `lm:` rows.
/// The property panel keeps the stand-ins, so the values stay editable without the page.
fn dom_rows(n: &workflow::Node, def: Option<&crate::registry::NodeDef>, mut ws: Vec<Widget>) -> Vec<Widget> {
    let dom = crate::implant::dom_widgets(&n.id, &n.ty);
    // Image BBox Layout is drawn natively (bbox_widgets): its page editor would be a second,
    // out-of-sync copy that swallows drops (they never reach our upload_target).
    if dom.is_empty() || n.ty == "ImageBBoxLayout" {
        return ws;
    }
    let lm = lm_indices(n).is_some();
    if lm && !LM_PAGE.with(std::cell::Cell::get) {
        return ws; // ComfyGNOME.LoraRows = canvas: keep our own rows, the page's editor stays off-canvas
    }
    // The page draws these widgets itself: drop the canvas stand-in (same name, or same
    // widget index — keys of plain rows are the `widgets_values` index).
    ws.retain(|w| !dom.iter().any(|(name, _, i)| *name == w.label || w.key == i.to_string()) && !(lm && (w.key == "lm+" || w.key.starts_with("lm:"))));
    // The saved value rides along: below zoom 0.5 the page is hidden and the canvas draws it itself.
    // `source` carries the input's placeholder ("Search LoRAs to add...") for an empty value.
    ws.extend(dom.into_iter().map(|(name, h, i)| {
        let mut w = Widget::new(&name, format!("dom:{name}"), WKind::Dom(h), n.widgets_values.get(i).cloned().unwrap_or(Value::Null));
        w.source = def.and_then(|d| d.inputs.iter().find(|x| x.name == name)).and_then(|x| x.opts["placeholder"].as_str()).unwrap_or_default().to_owned();
        w
    }));
    ws
}

/// Combos whose choices the web UI computes at runtime (Impact's wildcard databank,
/// Civitai lists …): the implant reports `widget.options.values`, replay them here so the
/// canvas lists exactly what native ComfyUI would list.
fn apply_options(n: &workflow::Node, ws: &mut [Widget]) {
    if n.options.is_empty() {
        return;
    }
    for w in ws.iter_mut() {
        let WKind::Combo(o) = &mut w.kind else { continue };
        if let Some(v) = n.options.get(&w.label).or_else(|| n.options.get(&w.key)) {
            if !v.is_empty() {
                *o = v.clone();
            }
        }
    }
}

/// Interior widgets of a subgraph instance that are not promoted to its sockets: the
/// property panel's ADVANCED INPUTS rows. Writes go through the same `p:<inner>:<idx>`
/// keys `apply_widget` already handles.
pub fn subgraph_advanced_widgets(wf: &Workflow, host: &workflow::Node, reg: &Registry) -> Vec<Widget> {
    let Some(sg) = wf.subgraphs.get(&host.ty) else { return Vec::new() };
    let mut promoted: Vec<(String, String)> = host
        .inputs
        .iter()
        .filter_map(|inp| {
            let widget = inp.widget.clone()?;
            let io = sg.inputs.iter().find(|s| s.name == inp.name)?;
            let l = sg.graph.links.values().find(|l| io.link_ids.contains(&l.id))?;
            Some((l.target_id.clone(), widget))
        })
        .collect();
    for p in host.properties["proxyWidgets"].as_array().into_iter().flatten() {
        if let (Some(id), Some(name)) = (p[0].as_str(), p[1].as_str()) {
            promoted.push((id.to_owned(), name.to_owned()));
        }
    }
    let mut out = Vec::new();
    for inner in &sg.graph.nodes {
        let Some(def) = reg.get(&inner.ty) else { continue };
        let label = node_label(wf, reg, inner);
        for s in prompt::widget_slots(inner, def).into_iter().filter(|s| s.role == Role::Value) {
            if promoted.iter().any(|(id, name)| id == &inner.id && name == &s.name) {
                continue;
            }
            // Driven by a wire into the inner node: nothing to edit here.
            if inner.inputs.iter().any(|i| i.widget.as_deref() == Some(s.name.as_str()) && i.link.is_some()) {
                continue;
            }
            let mut w = slot_widget(&s, format!("p:{}:{}", inner.id, s.idx));
            w.advanced = true;
            w.source = label.clone();
            let renamed = inner.inputs.iter().find(|i| i.widget.as_deref() == Some(s.name.as_str())).and_then(|i| i.label.clone());
            if let Some(l) = renamed.filter(|l| !l.is_empty()) {
                w.label = l;
            }
            out.push(w);
        }
    }
    out
}

/// `p:<inner>:<idx>` row of subgraph type `sg` → (inner node id, widget name).
pub fn interior_slot(wf: &Workflow, sg: &str, key: &str, reg: &Registry) -> Option<(String, String)> {
    let (inner_id, idx) = key.strip_prefix("p:")?.split_once(':')?;
    let idx: usize = idx.parse().ok()?;
    let inner = wf.subgraphs.get(sg)?.graph.node(inner_id)?;
    let s = prompt::widget_slots(inner, reg.get(&inner.ty)?).into_iter().find(|s| s.idx == idx)?;
    Some((inner_id.to_owned(), s.name))
}

/// Image BBox Layout keeps its picture, boxes and mask in hidden widgets; the web
/// extension draws an upload button, a preview with the boxes and an editor instead.
/// Slots by name, so a reordered node definition still lines up.
pub(crate) fn bbox_slots(n: &workflow::Node, reg: &Registry) -> Option<HashMap<String, WSlot>> {
    let m: HashMap<String, WSlot> = prompt::widget_slots(n, reg.get(&n.ty)?).into_iter().map(|s| (s.name.clone(), s)).collect();
    (m.contains_key("image") && m.contains_key("bbox_data")).then_some(m)
}

fn bbox_str<'a>(m: &'a HashMap<String, WSlot>, k: &str) -> &'a str {
    m.get(k).and_then(|s| s.value.as_str()).unwrap_or_default()
}

fn bbox_widgets(n: &workflow::Node, reg: &Registry, images: &mut Vec<String>) -> Vec<Widget> {
    let m = bbox_slots(n, reg).unwrap_or_default();
    const HIDDEN: [&str; 6] = ["image", "bbox_data", "mask_file", "mask_mode", "mask_grow", "mask_feather"];
    let image = bbox_str(&m, "image");
    let boxes = crate::maskedit::parse_boxes(bbox_str(&m, "bbox_data"));
    let painted = !bbox_str(&m, "mask_file").is_empty();
    let show_prompt = n.properties["show_prompt"].as_bool().unwrap_or(false);
    // The web extension shows either the prompt box or the region editor, never both.
    let mut up = Widget::new("📁 Upload image…", "bbox:upload", WKind::Button, Value::Null);
    up.structural = true;
    let mut out = vec![up, Widget::new("image", "bbox:image", WKind::ReadOnly, Value::from(if image.is_empty() { "(none)" } else { image }))];
    if !image.is_empty() && !show_prompt {
        images.push(image_query(image));
    }
    let mut slots: Vec<&WSlot> = m.values().filter(|s| !HIDDEN.contains(&s.name.as_str()) && s.name != "prompt").collect();
    slots.sort_by_key(|s| s.idx);
    out.extend(slots.into_iter().map(|s| slot_widget(s, s.idx.to_string())));
    let mut toggle = Widget::new("prompt box", "bbox:show_prompt", WKind::Bool, Value::Bool(show_prompt));
    toggle.structural = true;
    out.push(toggle);
    if show_prompt {
        if let Some(s) = m.get("prompt") {
            out.push(slot_widget(s, s.idx.to_string()));
        }
        return out;
    }
    let mut edit = Widget::new("✏ Edit boxes & mask", "bbox:edit", WKind::Button, Value::Null);
    edit.structural = true;
    out.push(edit);
    let summary = format!("{} box{}{}", boxes.len(), if boxes.len() == 1 { "" } else { "es" }, if painted { " · mask painted" } else { "" });
    out.push(Widget::new("regions", "bbox:summary", WKind::ReadOnly, Value::from(summary)));
    out
}

/// Boxes and painted mask drawn over the Image BBox Layout preview.
fn bbox_overlay(n: &workflow::Node, reg: &Registry) -> Option<canvas::Overlay> {
    if n.ty != "ImageBBoxLayout" {
        return None;
    }
    let m = bbox_slots(n, reg)?;
    let mask = Some(bbox_str(&m, "mask_file")).filter(|v| !v.is_empty()).map(image_query);
    let boxes = crate::maskedit::parse_boxes(bbox_str(&m, "bbox_data")).iter().map(|b| ([b.x, b.y, b.w, b.h], b.subtract)).collect();
    Some(canvas::Overlay { mask, boxes, alpha_mask: false })
}

pub(crate) fn truthy_opt(i: &Input, k: &str) -> bool {
    i.opts[k].as_bool().unwrap_or(false)
}

fn set_at(vals: &mut Value, idx: usize, v: Value) {
    if let Value::Array(a) = vals {
        if a.len() <= idx {
            a.resize(idx + 1, Value::Null);
        }
        a[idx] = v;
    }
}

/// Write a canvas widget edit (see `build_widgets` for the key scheme) into the model.
/// `graph` is the one on screen; `first_lora` seeds new Power Lora rows.
/// Returns false when the key is not a model edit (e.g. an upload button).
pub fn apply_widget(wf: &mut Workflow, path: &[String], node_id: &str, key: &str, v: Value, first_lora: &str) -> bool {
    let graph = match path.last() {
        Some(p) => match wf.subgraphs.get_mut(p) {
            Some(sg) => &mut sg.graph,
            None => return false,
        },
        None => &mut wf.root,
    };
    let Some(ni) = graph.nodes.iter().position(|n| n.id == node_id) else { return false };
    if key == "ere" {
        let node = &mut graph.nodes[ni];
        let mut tags = v.clone();
        if tags.is_object() {
            // Ops handled here: shuffle (Randomizer): keep the active count, move it to random tags.
            if tags["op"] != "random" {
                return false;
            }
            let cur = crate::erenodes::tags(&node.properties);
            let mut list: Vec<Value> = cur.as_array().cloned().unwrap_or_default();
            let count = list.iter().filter(|t| crate::erenodes::active(t)).count();
            for i in (1..list.len()).rev() {
                list.swap(i, (rand_u64() % (i as u64 + 1)) as usize);
            }
            for (i, t) in list.iter_mut().enumerate() {
                t["active"] = Value::Bool(i < count);
            }
            tags = Value::Array(list);
        }
        crate::erenodes::store(&mut node.properties, &tags);
        return true;
    }
    if let Some(g) = key.strip_prefix("group:").and_then(|g| g.parse::<usize>().ok()) {
        // rgthree "always one": picking a group turns the others off, the last one can't be turned off.
        let shown = fast_groups(graph, &graph.nodes[ni]);
        let on = v.as_bool().unwrap_or(false);
        let others_on = shown.iter().filter(|&&o| o != g).any(|&o| group_members(graph, o).iter().any(|&k| graph.nodes[k].mode == 0));
        let always_one = graph.nodes[ni].properties["toggleRestriction"].as_str() == Some("always one");
        if !on && always_one && !others_on {
            return true;
        }
        let todo: Vec<(usize, bool)> = if on && always_one {
            shown.iter().map(|&o| (o, o == g)).collect()
        } else {
            vec![(g, on)]
        };
        for (gi, on) in todo {
            for k in group_members(graph, gi) {
                if k != ni {
                    graph.nodes[k].mode = if on { 0 } else { workflow::MODE_BYPASS };
                }
            }
        }
        return true;
    }
    if let Some(vi) = key.strip_prefix("w:").and_then(|i| i.parse::<usize>().ok()) {
        // Promoted widget on a subgraph instance: the value lives on the instance, at the
        // widget position of its input socket.
        set_at(&mut graph.nodes[ni].widgets_values, vi, v);
        return true;
    }
    if let Some(inner) = key.strip_prefix("p:") {
        let (Some((id, idx)), Some(ty)) = (inner.rsplit_once(':'), Some(graph.nodes[ni].ty.clone())) else { return false };
        let Ok(idx) = idx.parse() else { return false };
        if let Some(n) = wf.subgraphs.get_mut(&ty).and_then(|sg| sg.graph.nodes.iter_mut().find(|n| n.id == id)) {
            set_at(&mut n.widgets_values, idx, v);
        }
        return true;
    }
    let node = &mut graph.nodes[ni];
    if key == "lora+" {
        if let Value::Array(a) = &mut node.widgets_values {
            // [{} divider, header, loras…, {} divider, "" add-button]: new rows go before the second divider.
            let at = a.iter().rposition(|v| v.as_object().is_some_and(|o| !o.contains_key("lora") && !o.contains_key("type"))).filter(|&i| i > 1).unwrap_or(a.len());
            a.insert(at, json!({"on": true, "lora": first_lora, "strength": 1, "strengthTwo": null}));
        }
        return true;
    }
    if let Some(i) = key.strip_prefix("lora:").and_then(|i| i.parse::<usize>().ok()) {
        if let Value::Array(a) = &mut node.widgets_values {
            match v {
                Value::Null if i < a.len() => {
                    a.remove(i);
                }
                v => set_at(&mut node.widgets_values, i, v),
            }
        }
        return true;
    }
    if key == "stack+" || key.starts_with("stack:") {
        let i = key.strip_prefix("stack:").and_then(|i| i.parse::<usize>().ok());
        // "➕ Add LoRA" emits Null: append a row on the first available LoRA.
        let row = if i.is_none() && v.is_null() { json!({"on": true, "lora": first_lora, "strength": 1.0}) } else { v };
        crate::dasiwa::stack_set(&mut node.widgets_values, i, &row);
        // The web UI mirrors the hidden string into `properties.stack_data` too.
        if let Some(s) = node.widgets_values.get(2).and_then(Value::as_str) {
            node.properties["stack_data"] = Value::String(s.to_owned());
        }
        return true;
    }
    if let Some((ti, _)) = lm_indices(node) {
        // Prompt edits, row toggles, strength changes and removals all update the
        // hidden `loras` array. Toggling only flips `active`; text is untouched, which
        // matches LoraManager (an inactive row keeps its tag).
        if key == ti.to_string() {
            let text = v.as_str().unwrap_or_default().to_owned();
            if crate::implant::live() {
                set_at(&mut node.widgets_values, ti, json!(text)); // LoRA Manager's own callback merges the rows
                return true;
            }
            let existing = node.widgets_values.get(lm_indices(node).unwrap().1).and_then(Value::as_array).cloned().unwrap_or_default();
            let entries = lm_merge_entries(&text, &existing);
            lm_store(node, &entries, Some(text));
            return true;
        }
        if key == "lm+" || key.starts_with("lm:") {
            let i = key.strip_prefix("lm:").and_then(|i| i.parse::<usize>().ok());
            let mut entries = lm_entries(node);
            let old_text = node.widgets_values.get(ti).and_then(Value::as_str).unwrap_or_default().to_owned();
            match (i, v) {
                (None, _) => entries.push(json!({
                    "name": first_lora, "strength": 1.0, "clipStrength": 1.0,
                    "active": true, "expanded": false
                })),
                (Some(i), Value::Null) if i < entries.len() => { entries.remove(i); }
                (Some(i), v) if i < entries.len() => {
                    let old_name = lm_name(&entries[i]).to_owned();
                    let old_strength = entries[i]["strength"].as_f64().unwrap_or(1.0);
                    let name = v["lora"].as_str().unwrap_or(&old_name).to_owned();
                    let strength = v["strength"].as_f64().unwrap_or(old_strength);
                    if let Some(on) = v["on"].as_bool() {
                        entries[i]["active"] = json!(on);
                    }
                    entries[i]["name"] = json!(name);
                    entries[i]["strength"] = json!(strength);
                    if entries[i].get("clipStrength").is_none() {
                        entries[i]["clipStrength"] = json!(strength);
                    }
                }
                _ => return true,
            }
            if crate::implant::live() {
                lm_store(node, &entries, None); // its row callback rewrites the text
                return true;
            }
            // Replace/remove/add changes the text; toggling does not.
            let text = lm_text_apply(&entries, &old_text);
            lm_store(node, &entries, Some(text));
            return true;
        }
    }
    if let Some(rest) = key.strip_prefix("pick:") {
        let mut it = rest.splitn(3, ':');
        let (Some(Ok(idx)), Some(Ok(t)), Some(ph)) = (it.next().map(str::parse), it.next().map(str::parse), it.next()) else { return false };
        set_at(&mut node.widgets_values, idx, v);
        picker_append(node, idx, t, ph);
        return true;
    }
    if let Some(i) = key.strip_prefix("show:").and_then(|i| i.parse::<usize>().ok()) {
        set_at(&mut node.widgets_values, i, v);
        return true;
    }
    match key.parse::<usize>() {
        Ok(idx) => {
            set_at(&mut node.widgets_values, idx, v);
            // DaSiWa seed panel: keep `seed_value` showing the panel's last seed.
            if node.ty == crate::dasiwa::SEED_CONTROL && idx == 1 {
                let raw = node.widgets_values[1].as_str().unwrap_or("").to_owned();
                if let Some(n) = crate::dasiwa::SeedState::parse(&raw).last_seed.and_then(|s| s.parse::<u64>().ok()) {
                    set_at(&mut node.widgets_values, 0, json!(n));
                }
            }
            true
        }
        Err(_) => false,
    }
}

/// Blanket rule for "picker" combos (easy wildcards, easy prompt, wildcardsMatrix, …): the
/// first option is an instruction like "Select the LoRA to add to the text"; the node's JS
/// appends a pick to the text widget and snaps back. Returns that placeholder.
fn picker_placeholder(i: &Input) -> Option<&str> {
    let Kind::Combo(o) = &i.kind else { return None };
    let ph = o.first()?.as_str();
    let l = ph.to_lowercase();
    (o.len() > 1 && l.contains("select") && l.contains("add") && l.contains("text")).then_some(ph)
}

/// Append the pick at `idx` to the text at `t` and reset the combo to `placeholder`.
/// LoRA pickers add `<lora:NAME>` (".safetensors" dropped, no separator, as easy-use does);
/// anything else joins with ", " unless the text is empty or already ends in a separator.
/// ponytail: easy prompt's JS uses " " for prefix/subject/background; ", " is close enough for CLIP.
fn picker_append(n: &mut workflow::Node, idx: usize, t: usize, placeholder: &str) {
    let Some(pick) = n.widgets_values.get(idx).and_then(Value::as_str).filter(|p| *p != placeholder).map(str::to_owned) else { return };
    let mut text = n.widgets_values.get(t).and_then(Value::as_str).unwrap_or_default().to_owned();
    if placeholder.to_lowercase().contains("lora") {
        text += &format!("<lora:{}>", pick.strip_suffix(".safetensors").unwrap_or(&pick));
    } else {
        if !text.is_empty() && !text.ends_with([',', ' ', '\n']) {
            text += ", ";
        }
        text += &pick;
    }
    set_at(&mut n.widgets_values, t, Value::String(text));
    set_at(&mut n.widgets_values, idx, Value::String(placeholder.to_owned()));
}

pub(crate) fn rand_u64() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    std::collections::hash_map::RandomState::new().build_hasher().finish()
}

/// Apply every `control_after_generate` (fixed / increment / decrement / randomize), as the
/// web frontend does after queueing. Muted/bypassed nodes are left alone.
/// ponytail: subgraph-internal nodes bump even when their host is bypassed; track instances if that matters.
pub fn bump_controls(wf: &mut Workflow, reg: &Registry) {
    let graphs = std::iter::once(&mut wf.root).chain(wf.subgraphs.values_mut().map(|s| &mut s.graph));
    for g in graphs {
        for n in g.nodes.iter_mut().filter(|n| n.mode == 0) {
            let Some(def) = reg.get(&n.ty) else { continue };
            let slots = prompt::widget_slots(n, def);
            for pair in slots.windows(2) {
                let (v, c) = (&pair[0], &pair[1]);
                if c.role != Role::Control || v.role != Role::Value {
                    continue;
                }
                let num = |k: &str, d: f64| v.input.opts[k].as_f64().unwrap_or(d);
                let (min, max) = (num("min", 0.0), num("max", 9007199254740991.0).min(9007199254740991.0));
                let cur = v.value.as_i64().unwrap_or(0);
                let new = match c.value.as_str() {
                    Some("increment") => cur.saturating_add(num("step", 1.0) as i64),
                    Some("decrement") => cur.saturating_sub(num("step", 1.0) as i64),
                    Some("randomize") => min as i64 + (rand_u64() % ((max - min) as u64 + 1)) as i64,
                    _ => continue,
                };
                set_at(&mut n.widgets_values, v.idx, Value::from(new.clamp(min as i64, max as i64)));
            }
        }
    }
}

/// Build the scene for `graph`, which is either the workflow root or a subgraph
/// definition (shown standalone: boundary slots become pseudo-nodes).
/// Like litegraph, the input holding the link id wins over a stale `target_slot`
/// (files saved after a node's inputs were reordered disagree).
fn target_slot(graph: &Graph, l: &workflow::Link) -> usize {
    graph.node(&l.target_id).and_then(|n| n.inputs.iter().position(|i| i.link == Some(l.id))).unwrap_or(l.target_slot)
}

pub fn scene(
    wf: &Workflow,
    graph: &Graph,
    def: Option<&Subgraph>,
    reg: &Registry,
) -> (Vec<Node>, Vec<canvas::Link>, Vec<Group>) {
    let mut nodes: Vec<Node> = Vec::with_capacity(graph.nodes.len() + 2);
    let mut index: HashMap<String, usize> = HashMap::new();

    // Subgraph boundaries (litegraph SubgraphInputNode / SubgraphOutputNode): a bracket with
    // one socket per input/output plus the always-present empty one below the last, where a
    // dropped wire becomes a new input/output (`grow_io`).
    if let Some(d) = def {
        let (ins, outs) = default_io_rects(graph);
        for (id, io, rect, out) in [
            (SUBGRAPH_INPUT_ID, &d.inputs, d.input_node.unwrap_or(ins), false),
            (SUBGRAPH_OUTPUT_ID, &d.outputs, d.output_node.unwrap_or(outs), true),
        ] {
            let mut slots = socket(io);
            slots.push(Slot::default());
            index.insert(id.to_owned(), nodes.len());
            nodes.push(Node {
                id: id.to_owned(),
                title: if out { "Outputs" } else { "Inputs" }.to_owned(),
                pos: (rect[0], rect[1]),
                size: (rect[2], rect[3]),
                inputs: if out { slots.clone() } else { Vec::new() },
                outputs: if out { Vec::new() } else { slots },
                io: Some(out),
                ..Node::default()
            });
        }
    }

    for n in &graph.nodes {
        let node_def = reg.get(&n.ty);
        // Subgraph instances have the definition uuid as `type`; litegraph titles them by the definition name.
        let title = n
            .title
            .clone()
            .or_else(|| wf.subgraphs.get(&n.ty).map(|s| s.name.clone()))
            .or_else(|| node_def.map(|d| d.display_name.clone()))
            .unwrap_or_else(|| n.ty.clone());
        let reroute = n.ty == "Reroute";
        let mut images = Vec::new();
        let widgets = dom_rows(n, node_def, build_widgets(wf, graph, n, reg, &mut images));
        // Saved sizes can be tiny/garbage in old files; `Node::relayout` grows the height to fit.
        // A GNOME-shrunk node keeps its size only while the file still holds the size we wrote.
        let kept = n.properties["ComfyGNOME.size"].as_array().and_then(|a| {
            let f: Vec<f64> = a.iter().filter_map(|v| v.as_f64()).collect();
            (f.len() == 4 && (f[2], f[3]) == n.size).then(|| (f[0], f[1]))
        });
        let size = if reroute { (60.0, 26.0) } else { let s = kept.unwrap_or(n.size); (s.0.max(120.0), s.1.max(40.0)) };
        let mut inputs: Vec<Slot> = n
            .inputs
            .iter()
            .map(|i| Slot {
                label: i.widget.clone().filter(|w| *w != i.name).unwrap_or_else(|| i.name.clone()),
                ty: i.ty.clone(),
                opt: node_def.is_some_and(|d| d.inputs.iter().any(|x| x.optional && x.name == i.name.as_str())),
                list: false,
            })
            .collect();
        let base = inputs.len();
        // The web UI gives every declared widget an input socket when it loads a file; the
        // file only stores those once converted, so old files lose the dot. Add them back.
        if let Some(d) = node_def {
            for i in d.inputs.iter().filter(|i| i.is_widget()) {
                if !inputs.iter().any(|s| s.label == i.name) {
                    inputs.push(Slot { label: i.name.clone(), ty: i.type_name().to_owned(), opt: i.optional, list: false });
                }
            }
        }
        // Load Image masks (`clipspace/…`) live in the picture's alpha: tint them like the web preview.
        let overlay = bbox_overlay(n, reg).or_else(|| {
            let clip = n.ty != "ImageBBoxLayout" && images.first().is_some_and(|q| q.contains("subfolder=clipspace"));
            clip.then(|| canvas::Overlay { alpha_mask: true, ..Default::default() })
        });
        let mut node = Node {
            id: n.id.clone(),
            title: if reroute { String::new() } else { title },
            tip: node_def.map(|d| d.description.clone()).unwrap_or_default(),
            reroute,
            pos: n.pos,
            size,
            inputs,
            // `output_is_list` → litegraph GRID_SHAPE, like the frontend's addOutputs.
            outputs: n
                .outputs
                .iter()
                .enumerate()
                .map(|(j, o)| Slot {
                    label: o.name.clone(),
                    ty: o.ty.clone(),
                    list: node_def.is_some_and(|d| d.output_is_list.get(j) == Some(&true)),
                    ..Default::default()
                })
                .collect(),
            widgets,
            images,
            overlay,
            color: n.color.as_deref().and_then(parse_color),
            bgcolor: n.bgcolor.as_deref().and_then(parse_color),
            mode: n.mode,
            collapsed: n.collapsed,
            pinned: n.pinned,
            subgraph: wf.subgraphs.contains_key(&n.ty),
            shape: n.shape,
            label: (n.ty == "Label (rgthree)").then(|| {
                let p = &n.properties;
                canvas::Label {
                    size: p["fontSize"].as_f64().unwrap_or(12.0),
                    color: p["fontColor"].as_str().and_then(parse_color).unwrap_or(0xffffff),
                    bg: p["backgroundColor"].as_str().and_then(parse_color),
                    align: match p["textAlign"].as_str() { Some("center") => 0.5, Some("right") => 1.0, _ => 0.0 },
                    pad: p["padding"].as_f64().unwrap_or(0.0),
                }
            }),
            ..Node::default()
        };
        // A widget sits on the socket whose name it carries, so its dot is on that row.
        for w in &mut node.widgets {
            if w.input.is_none() {
                w.input = node.inputs.iter().position(|s| s.label == w.label);
            }
        }
        grow_widget_slots(&mut node);
        prune_extra_slots(&mut node, base);
        index.insert(n.id.clone(), nodes.len());
        nodes.push(node);
    }

    let links = graph
        .links
        .values()
        .filter_map(|l| {
            let a = *index.get(l.origin_id.as_str())?;
            let b = *index.get(l.target_id.as_str())?;
            Some(Link { from: a, from_slot: l.origin_slot, to: b, to_slot: target_slot(graph, l), parent: l.parent })
        })
        .collect();

    let groups = graph
        .groups
        .iter()
        .map(|g| Group { title: g.title.clone(), rect: g.bounding, color: g.color.as_deref().and_then(parse_color) })
        .collect();

    (nodes, links, groups)
}

/// Drop the sockets added for declared widgets that a special-cased builder never drew.
fn prune_extra_slots(n: &mut Node, base: usize) {
    let mut i = base;
    while i < n.inputs.len() {
        if n.widgets.iter().any(|w| w.input == Some(i)) {
            i += 1;
            continue;
        }
        n.inputs.remove(i);
        for w in &mut n.widgets {
            if let Some(k) = w.input.filter(|k| *k > i) {
                w.input = Some(k - 1);
            }
        }
    }
}

/// rgthree's Power Lora rows are built in JS, so the file has no input behind them and
/// the row gets no socket. Name one per row like the widget (`lora_1`…, any type) so the
/// row can be linked; `sync` materialises the real `Input` once a wire lands on it.
fn grow_widget_slots(n: &mut Node) {
    let mut row = 0;
    for w in &mut n.widgets {
        if !w.key.starts_with("lora:") { continue; }
        row += 1;
        if w.input.is_some() { continue; }
        let name = format!("lora_{row}");
        let idx = match n.inputs.iter().position(|s| s.label == name) {
            Some(i) => i,
            None => {
                n.inputs.push(Slot { label: name, ty: "*".to_owned(), ..Default::default() });
                n.inputs.len() - 1
            }
        };
        w.input = Some(idx);
    }
}

/// Write the edited scene back into `graph` (positions + wiring), keeping link ids
/// of untouched wires. Links touching the subgraph boundary (-10 / -20) survive,
/// since those pseudo-nodes are not in `graph.nodes`.
/// `Comfy.Node.BypassAllLinksOnDelete` (default true), read with the user's settings.
pub static KEEP_ALL_LINKS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);

/// Remove node `id`, first rewiring each input's source to whatever its outputs fed, like
/// litegraph's `deleteSelected` → `connectInputToOutput`: index-to-index first, then (when
/// `keep_all`, setting `Comfy.Node.BypassAllLinksOnDelete`) any remaining input to the first
/// compatible output. Deleting a LoRA loader between two MODEL sockets keeps MODEL→MODEL.
pub fn delete_node_bridging(g: &mut Graph, id: &str, keep_all: bool) {
    let Some(node) = g.node(id).cloned() else { return };
    let in_link = |g: &Graph, i: usize| -> Option<workflow::Link> {
        let lid = node.inputs.get(i)?.link?;
        g.links.get(&lid).filter(|l| l.target_id == id && l.origin_id != id).cloned()
    };
    let bridge = |g: &mut Graph, out: usize, src: &workflow::Link| {
        let outs: Vec<i64> = g.links.values().filter(|l| l.origin_id == id && l.origin_slot == out).map(|l| l.id).collect();
        for lid in outs {
            let Some(l) = g.links.get_mut(&lid) else { continue };
            l.origin_id = src.origin_id.clone();
            l.origin_slot = src.origin_slot;
            l.ty = src.ty.clone();
            l.parent = src.parent;
            if let Some(o) = g.nodes.iter_mut().find(|n| n.id == src.origin_id).and_then(|n| n.outputs.get_mut(src.origin_slot)) {
                if !o.links.contains(&lid) {
                    o.links.push(lid);
                }
            }
        }
    };
    for (i, inp) in node.inputs.iter().enumerate() {
        let Some(o) = node.outputs.get(i) else { continue };
        if !canvas::compatible(&o.ty, &inp.ty) && !canvas::compatible(&inp.ty, &o.ty) { continue }
        if let Some(src) = in_link(g, i) {
            bridge(g, i, &src);
        }
    }
    if keep_all {
        for (i, inp) in node.inputs.iter().enumerate() {
            let Some(src) = in_link(g, i) else { continue };
            if let Some(out) = node.outputs.iter().position(|o| canvas::compatible(&o.ty, &inp.ty) || canvas::compatible(&inp.ty, &o.ty)) {
                bridge(g, out, &src);
            }
        }
    }
    let dead: Vec<i64> = g.links.values().filter(|l| l.origin_id == id || l.target_id == id).map(|l| l.id).collect();
    for lid in &dead {
        g.links.remove(lid);
    }
    for n in &mut g.nodes {
        for o in &mut n.outputs {
            o.links.retain(|l| !dead.contains(l));
            o.links.sort_unstable();
        }
    }
    g.nodes.retain(|n| n.id != id);
}

pub fn sync(graph: &mut Graph, nodes: &[Node], links: &[Link], groups: &[Group]) {
    for (i, n) in nodes.iter().enumerate() {
        if let Some(w) = graph.nodes.iter_mut().find(|w| w.id == n.id) {
            w.pos = n.pos;
            // ComfyUI never clamps on load, so a node smaller than its computeSize overlaps its
            // widgets there. Write the clamped size; keep ours in a property for GNOME round-trips.
            let rows = n.inputs.len().saturating_sub(n.widgets.iter().filter(|x| x.input.is_some()).count()).max(n.outputs.len()).max(1) as f64;
            let mw = (30.0 + n.title.chars().count() as f64 * 8.4 + 10.0).max(if n.widgets.is_empty() { 140.0 } else { 210.0 });
            let mh = rows * 20.0 + if n.widgets.is_empty() { 0.0 } else { n.widgets.len() as f64 * 24.0 + 8.0 } + 6.0;
            let big = if n.reroute || n.collapsed { n.size } else { (n.size.0.max(mw), n.size.1.max(mh)) };
            if let Some(o) = w.properties.as_object_mut().filter(|_| big == n.size) {
                o.remove("ComfyGNOME.size");
            } else if big != n.size {
                if w.properties.is_null() {
                    w.properties = serde_json::json!({});
                }
                w.properties["ComfyGNOME.size"] = serde_json::json!([n.size.0, n.size.1, big.0, big.1]);
            }
            w.size = big;
            w.collapsed = n.collapsed;
            // A wire on a JS-built widget socket (LoRA rows) needs a real input, otherwise
            // the prompt and the saved file would drop it.
            let wired = links.iter().filter(|l| l.to == i).map(|l| l.to_slot + 1).max().unwrap_or(0);
            let end = wired.min(n.inputs.len());
            if end > w.inputs.len() {
                let extra: Vec<crate::workflow::Input> = n.inputs[w.inputs.len()..end]
                    .iter()
                    .map(|s| crate::workflow::Input {
                        name: s.label.clone(),
                        ty: s.ty.clone(),
                        link: None,
                        widget: None,
                        label: None,
                    })
                    .collect();
                w.inputs.extend(extra);
            }
        }
    }
    for (g, s) in graph.groups.iter_mut().zip(groups) {
        g.bounding = s.rect;
    }
    let mut slot_of: HashMap<String, usize> = HashMap::with_capacity(graph.nodes.len());
    for (i, n) in graph.nodes.iter().enumerate() {
        slot_of.insert(n.id.clone(), i);
    }

    let mut ids: HashMap<(String, usize, String, usize), i64> = graph
        .links
        .values()
        .map(|l| ((l.origin_id.clone(), l.origin_slot, l.target_id.clone(), target_slot(graph, l)), l.id))
        .collect();
    let mut next = graph.links.keys().copied().max().unwrap_or(0) + 1;
    for n in &mut graph.nodes {
        for i in &mut n.inputs {
            i.link = None;
        }
        for o in &mut n.outputs {
            o.links.clear();
        }
    }

    let mut wired = HashMap::with_capacity(links.len());
    for l in links {
        let (Some(from), Some(to)) = (nodes.get(l.from), nodes.get(l.to)) else { continue };
        let id = match ids.remove(&(from.id.clone(), l.from_slot, to.id.clone(), l.to_slot)) {
            Some(id) => id,
            None => {
                next += 1;
                next - 1
            }
        };
        if let Some(&i) = slot_of.get(&from.id) {
            if let Some(o) = graph.nodes[i].outputs.get_mut(l.from_slot) {
                o.links.push(id);
            }
        }
        if let Some(&i) = slot_of.get(&to.id) {
            if let Some(inp) = graph.nodes[i].inputs.get_mut(l.to_slot) {
                inp.link = Some(id);
            }
        }
        let ty = from.outputs.get(l.from_slot).map(|s| s.ty.clone()).unwrap_or_default();
        wired.insert(
            id,
            workflow::Link {
                id,
                origin_id: from.id.clone(),
                origin_slot: l.from_slot,
                target_id: to.id.clone(),
                target_slot: l.to_slot,
                ty,
                parent: l.parent,
            },
        );
    }
    // ComfyUI stores an output's link ids in ascending order; keep it that way so a
    // save produces no diff noise in the user's own files.
    for n in &mut graph.nodes {
        for o in &mut n.outputs {
            o.links.sort_unstable();
        }
    }
    graph.links = wired;
}

/// Where litegraph would put boundaries a file doesn't place: left / right of the nodes.
fn default_io_rects(graph: &Graph) -> ([f64; 4], [f64; 4]) {
    let (mut x0, mut y0, mut x1) = (f64::MAX, f64::MAX, f64::MIN);
    for n in &graph.nodes {
        x0 = x0.min(n.pos.0);
        y0 = y0.min(n.pos.1);
        x1 = x1.max(n.pos.0 + n.size.0);
    }
    if graph.nodes.is_empty() {
        (x0, y0, x1) = (0.0, 0.0, 400.0);
    }
    ([x0 - 200.0, y0, 128.0, 48.0], [x1 + 80.0, y0, 128.0, 48.0])
}

/// A wire dropped on the Outputs node's trailing empty socket becomes a subgraph output named
/// after the node output feeding it (litegraph `EmptySubgraphOutput.connect`), mirrored as a
/// new output on every instance.
pub fn grow_outputs(wf: &mut Workflow, id: &str) {
    let Some(sg) = wf.subgraphs.get(id) else { return };
    let want = sg.graph.links.values().filter(|l| l.target_id == SUBGRAPH_OUTPUT_ID).map(|l| l.target_slot + 1).max().unwrap_or(0);
    if want <= sg.outputs.len() {
        return;
    }
    let mut fresh: Vec<(String, String)> = Vec::new();
    for i in sg.outputs.len()..want {
        let src = sg.graph.links.values().find(|l| l.target_id == SUBGRAPH_OUTPUT_ID && l.target_slot == i);
        let (base, ty) = src
            .and_then(|l| sg.graph.node(&l.origin_id).and_then(|n| n.outputs.get(l.origin_slot)).map(|o| (o.name.clone(), o.ty.clone())))
            .unwrap_or((format!("output{i}"), String::new()));
        let mut name = base.clone();
        let mut k = 2;
        while sg.outputs.iter().any(|io| io.name == name) || fresh.iter().any(|(n, _)| *n == name) {
            name = format!("{base}_{k}");
            k += 1;
        }
        fresh.push((name, ty));
    }
    if let Some(sg) = wf.subgraphs.get_mut(id) {
        for (name, ty) in &fresh {
            sg.outputs.push(SubgraphIo { name: name.clone(), ty: ty.clone(), link_ids: Vec::new() });
            sg.auto_out.push(name.clone());
        }
    }
    let mut graphs: Vec<&mut Graph> = vec![&mut wf.root];
    graphs.extend(wf.subgraphs.values_mut().map(|s| &mut s.graph));
    for g in graphs {
        for n in g.nodes.iter_mut().filter(|n| n.ty == id) {
            for (name, ty) in &fresh {
                n.outputs.push(crate::workflow::Output { name: name.clone(), ty: ty.clone(), links: Vec::new() });
            }
        }
    }
}

/// A subgraph node's outputs are its definition's (litegraph rebuilds them on every change).
/// Re-derive them so nothing that rewrites a node's sockets (an extension hook reporting the
/// mirror's stale copy, an old save) can leave an instance without an output it should have.
pub fn fit_instance_outputs(wf: &mut Workflow) {
    let defs: HashMap<String, Vec<(String, String)>> =
        wf.subgraphs.iter().map(|(id, s)| (id.clone(), s.outputs.iter().map(|o| (o.name.clone(), o.ty.clone())).collect())).collect();
    let mut graphs: Vec<&mut Graph> = vec![&mut wf.root];
    graphs.extend(wf.subgraphs.values_mut().map(|s| &mut s.graph));
    for g in graphs {
        for n in &mut g.nodes {
            let Some(outs) = defs.get(&n.ty) else { continue };
            for (i, (name, ty)) in outs.iter().enumerate() {
                match n.outputs.get_mut(i) {
                    Some(o) => {
                        o.name.clone_from(name);
                        o.ty.clone_from(ty);
                    }
                    None => n.outputs.push(crate::workflow::Output { name: name.clone(), ty: ty.clone(), links: Vec::new() }),
                }
            }
        }
    }
}

/// Outputs `grow_outputs` added go again once their last wire is cut, unless an instance
/// already feeds something from them (then they stay, like any saved output).
pub fn prune_outputs(wf: &mut Workflow, id: &str) {
    let Some(sg) = wf.subgraphs.get(id) else { return };
    let used = |name: &str| {
        std::iter::once(&wf.root)
            .chain(wf.subgraphs.values().map(|s| &s.graph))
            .any(|g| g.nodes.iter().any(|n| n.ty == id && n.outputs.iter().any(|o| o.name == name && !o.links.is_empty())))
    };
    let dead: Vec<usize> = (0..sg.outputs.len())
        .filter(|&i| sg.auto_out.contains(&sg.outputs[i].name) && sg.outputs[i].link_ids.is_empty() && !used(&sg.outputs[i].name))
        .collect();
    for &at in dead.iter().rev() {
        let Some(sg) = wf.subgraphs.get_mut(id) else { return };
        let name = sg.outputs.remove(at).name;
        sg.auto_out.retain(|a| *a != name);
        for l in sg.graph.links.values_mut().filter(|l| l.target_id == SUBGRAPH_OUTPUT_ID && l.target_slot > at) {
            l.target_slot -= 1;
        }
        // Instances lose the socket; wires from later outputs slide up with it.
        let mut graphs: Vec<&mut Graph> = vec![&mut wf.root];
        graphs.extend(wf.subgraphs.values_mut().map(|s| &mut s.graph));
        for g in graphs {
            let ids: Vec<String> = g.nodes.iter().filter(|n| n.ty == id && n.outputs.len() > at).map(|n| n.id.clone()).collect();
            for n in g.nodes.iter_mut().filter(|n| ids.contains(&n.id)) {
                n.outputs.remove(at);
            }
            for l in g.links.values_mut().filter(|l| ids.contains(&l.origin_id) && l.origin_slot > at) {
                l.origin_slot -= 1;
            }
        }
    }
}

/// A wire dropped on the Inputs node's trailing bare socket (`ty: ""` accepts anything)
/// becomes a real subgraph input, named after the node input it feeds and mirrored onto
/// every instance, so the new parameter shows up on the subgraph node.
pub fn grow_inputs(wf: &mut Workflow, id: &str) {
    let Some(sg) = wf.subgraphs.get(id) else { return };
    let Some(want) = sg
        .graph
        .links
        .values()
        .filter(|l| l.origin_id == SUBGRAPH_INPUT_ID)
        .map(|l| l.origin_slot + 1)
        .max()
    else {
        return;
    };
    if want <= sg.inputs.len() {
        return;
    }
    let mut fresh: Vec<(String, String)> = Vec::new();
    for i in sg.inputs.len()..want {
        let src = sg.graph.links.values().find(|l| l.origin_id == SUBGRAPH_INPUT_ID && l.origin_slot == i);
        let (base, ty) = src
            .and_then(|l| sg.graph.node(&l.target_id).and_then(|n| n.inputs.get(l.target_slot)).map(|inp| (inp.name.clone(), inp.ty.clone())))
            .unwrap_or((format!("input{i}"), String::new()));
        let mut name = base.clone();
        let mut k = 2;
        while sg.inputs.iter().any(|io| io.name == name) || fresh.iter().any(|(n, _)| *n == name) {
            name = format!("{base}_{k}");
            k += 1;
        }
        fresh.push((name, ty));
    }
    if let Some(sg) = wf.subgraphs.get_mut(id) {
        for (i, (name, ty)) in fresh.iter().enumerate() {
            let slot = sg.inputs.len() + i;
            for l in sg.graph.links.values_mut().filter(|l| l.origin_id == SUBGRAPH_INPUT_ID && l.origin_slot == slot) {
                l.ty = ty.clone();
            }
            sg.inputs.push(SubgraphIo { name: name.clone(), ty: ty.clone(), link_ids: Vec::new() });
            sg.auto.push(name.clone());
        }
    }
    let mut graphs: Vec<&mut crate::workflow::Graph> = vec![&mut wf.root];
    graphs.extend(wf.subgraphs.values_mut().map(|s| &mut s.graph));
    for g in graphs {
        for n in g.nodes.iter_mut().filter(|n| n.ty == id) {
            for (name, ty) in &fresh {
                n.inputs.push(crate::workflow::Input { name: name.clone(), ty: ty.clone(), link: None, widget: None, label: None });
            }
        }
    }
}

/// Drop subgraph inputs that only exist because a wire was dropped on the Inputs node,
/// once their last link is severed: the Inputs node row and the host node's socket go
/// away again, so the parameter does not linger after a disconnect.
pub fn prune_inputs(wf: &mut Workflow, id: &str) -> bool {
    let Some(sg) = wf.subgraphs.get(id) else { return false };
    let dead: Vec<usize> = sg
        .inputs
        .iter()
        .enumerate()
        .filter(|(_, io)| sg.auto.iter().any(|a| *a == io.name) && io.link_ids.is_empty())
        .map(|(i, _)| i)
        .collect();
    if dead.is_empty() {
        return false;
    }
    let names: Vec<String>;
    {
        let Some(sg) = wf.subgraphs.get_mut(id) else { return false };
        names = dead.iter().filter_map(|&i| sg.inputs.get(i).map(|io| io.name.clone())).collect();
        for &i in dead.iter().rev() {
            if i < sg.inputs.len() {
                sg.inputs.remove(i);
            }
        }
        sg.auto.retain(|a| !names.contains(a));
        // Slots to the right of a removed input move left; the remaining wires follow.
        for l in sg.graph.links.values_mut().filter(|l| l.origin_id == SUBGRAPH_INPUT_ID) {
            let below = dead.iter().filter(|&&d| d < l.origin_slot).count();
            l.origin_slot = l.origin_slot.saturating_sub(below);
        }
    }
    // The parameters are mirrored onto every instance node, where they are now unused.
    let mut graphs: Vec<&mut Graph> = vec![&mut wf.root];
    graphs.extend(wf.subgraphs.values_mut().map(|s| &mut s.graph));
    for g in graphs {
        for n in g.nodes.iter_mut().filter(|n| n.ty == id) {
            n.inputs.retain(|inp| inp.link.is_some() || !names.contains(&inp.name));
        }
    }
    true
}

/// Swap two entries of a node's `widgets_values` (Power Lora rows move up / down).
pub fn swap_widget_rows(wf: &mut Workflow, path: &[String], node_id: &str, a: usize, b: usize) -> bool {
    let graph = match path.last() {
        Some(p) => match wf.subgraphs.get_mut(p) {
            Some(sg) => &mut sg.graph,
            None => return false,
        },
        None => &mut wf.root,
    };
    let Some(n) = graph.nodes.iter_mut().find(|n| n.id == node_id) else { return false };
    let Value::Array(v) = &mut n.widgets_values else { return false };
    if a.max(b) >= v.len() {
        return false;
    }
    v.swap(a, b);
    true
}

/// Rebuild the subgraph's boundary `linkIds` from the wiring (they must agree).
pub fn sync_io(sg: &mut Subgraph) {
    let links = &sg.graph.links;
    for (i, io) in sg.inputs.iter_mut().enumerate() {
        io.link_ids = links
            .values()
            .filter(|l| l.origin_id == SUBGRAPH_INPUT_ID && l.origin_slot == i)
            .map(|l| l.id)
            .collect();
    }
    for (i, io) in sg.outputs.iter_mut().enumerate() {
        io.link_ids = links
            .values()
            .filter(|l| l.target_id == SUBGRAPH_OUTPUT_ID && l.target_slot == i)
            .map(|l| l.id)
            .collect();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn lora_rows_cross_loader_kinds() {
        let mut wf = Workflow::from_json(json!({"nodes": [
            {"id": 1, "type": "Power Lora Loader (rgthree)", "pos": [0, 0], "size": [300, 100],
             "widgets_values": [{}, {"type": "PowerLoraLoaderHeaderWidget"}, {"on": true, "lora": "a", "strength": 0.5}, {"on": false, "lora": "b", "strength": 1}, {}, ""]},
            {"id": 2, "type": "Power Lora Loader (rgthree)", "pos": [0, 0], "size": [300, 100],
             "widgets_values": [{}, {"type": "PowerLoraLoaderHeaderWidget"}, {}, ""]}], "links": []})).unwrap();
        let rows = lora_rows(&wf.root.nodes[0]).unwrap();
        assert_eq!(rows.len(), 2);
        assert!(set_lora_rows(&mut wf.root.nodes[1], &rows));
        assert_eq!(lora_rows(&wf.root.nodes[1]).unwrap(), rows);
        let v = wf.root.nodes[1].widgets_values.as_array().unwrap();
        assert_eq!(v.len(), 6);
        assert_eq!(v[1]["type"], "PowerLoraLoaderHeaderWidget");
        assert_eq!(v[2]["lora"], "a");
        assert_eq!(v[5], "");
        // Replacing (not appending) on a second paste.
        assert!(set_lora_rows(&mut wf.root.nodes[1], &rows[..1]));
        assert_eq!(lora_rows(&wf.root.nodes[1]).unwrap().len(), 1);
    }

    #[test]
    fn delete_bridges_model_through_lora_loader() {
        // ckpt(1) -MODEL-> lora(2) -MODEL-> ksampler(3); clip too: ckpt -CLIP-> lora -CLIP-> enc(4)
        let mut w = Workflow::from_json(json!({
            "nodes": [
                {"id": 1, "type": "Ckpt", "pos": [0, 0], "inputs": [], "outputs": [
                    {"name": "MODEL", "type": "MODEL", "links": [1]}, {"name": "CLIP", "type": "CLIP", "links": [2]}]},
                {"id": 2, "type": "LoraLoader", "pos": [300, 0], "inputs": [
                    {"name": "model", "type": "MODEL", "link": 1}, {"name": "clip", "type": "CLIP", "link": 2}],
                    "outputs": [{"name": "MODEL", "type": "MODEL", "links": [3, 5]}, {"name": "CLIP", "type": "CLIP", "links": [4]}]},
                {"id": 3, "type": "KSampler", "pos": [600, 0], "inputs": [{"name": "model", "type": "MODEL", "link": 3}], "outputs": []},
                {"id": 4, "type": "Enc", "pos": [600, 200], "inputs": [{"name": "clip", "type": "CLIP", "link": 4}], "outputs": []},
                {"id": 5, "type": "KSampler", "pos": [600, 400], "inputs": [{"name": "model", "type": "MODEL", "link": 5}], "outputs": []}
            ],
            "links": [[1, 1, 0, 2, 0, "MODEL"], [2, 1, 1, 2, 1, "CLIP"], [3, 2, 0, 3, 0, "MODEL"], [4, 2, 1, 4, 0, "CLIP"], [5, 2, 0, 5, 0, "MODEL"]],
            "groups": []
        })).unwrap();
        delete_node_bridging(&mut w.root, "2", true);
        assert!(w.root.node("2").is_none());
        let src = |lid: i64| { let l = &w.root.links[&lid]; (l.origin_id.clone(), l.origin_slot, l.target_id.clone()) };
        assert_eq!(src(3), ("1".into(), 0, "3".into()));
        assert_eq!(src(5), ("1".into(), 0, "5".into()));
        assert_eq!(src(4), ("1".into(), 1, "4".into()));
        assert_eq!(w.root.links.len(), 3);
        assert_eq!(w.root.node("1").unwrap().outputs[0].links, vec![3, 5]);
        // A node with nothing feeding it just loses its links.
        delete_node_bridging(&mut w.root, "1", true);
        assert!(w.root.links.is_empty());
    }

    fn wf() -> Workflow {
        Workflow::from_json(json!({
            "nodes": [
                {"id": 1, "type": "A", "pos": [0, 0], "inputs": [], "outputs": [{"name": "a", "type": "IMAGE", "links": [7]}]},
                {"id": 2, "type": "B", "pos": [300, 0], "inputs": [{"name": "x", "type": "IMAGE", "link": 7}], "outputs": []}
            ],
            "links": [[7, 1, 0, 2, 0, "IMAGE"]],
            "groups": []
        }))
        .unwrap()
    }

    #[test]
    fn sync_reuses_ids_and_rewires() {
        let mut w = wf();
        let mut nodes = vec![
            Node { id: "1".into(), pos: (0.0, 0.0), ..Default::default() },
            Node { id: "2".into(), pos: (300.0, 0.0), ..Default::default() },
        ];
        nodes[1].pos = (400.0, 50.0);
        let mut links = vec![Link { from: 0, from_slot: 0, to: 1, to_slot: 0, parent: None }];
        sync(&mut w.root, &nodes, &links, &[]);
        assert_eq!(w.root.nodes[1].pos, (400.0, 50.0));
        assert_eq!(w.root.links.len(), 1);
        assert_eq!(w.root.links[&7].target_id, "2"); // id kept for an unchanged endpoint pair
        assert_eq!(w.root.nodes[0].outputs[0].links, vec![7]);
        assert_eq!(w.root.nodes[1].inputs[0].link, Some(7));

        links.clear();
        sync(&mut w.root, &nodes, &links, &[]);
        assert!(w.root.links.is_empty());
        assert_eq!(w.root.nodes[1].inputs[0].link, None);
        assert!(w.root.nodes[0].outputs[0].links.is_empty());
    }

    #[test]
    fn sync_keeps_boundary_links() {
        let mut w = Workflow::from_json(json!({
            "nodes": [],
            "links": [],
            "definitions": {"subgraphs": [{
                "id": "u1", "name": "Sub", "nodes": [], "links": [],
                "inputs": [{"name": "in", "type": "IMAGE", "linkIds": [3]}],
                "outputs": []
            }]}
        }))
        .unwrap();
        let sg = w.subgraphs.get_mut("u1").unwrap();
        sync(&mut sg.graph, &[], &[], &[]);
        sync_io(sg);
        assert!(sg.inputs[0].link_ids.is_empty(), "stale boundary link should be dropped");
    }

    #[test]
    fn lora_rows_get_sockets_and_a_wire_materialises_an_input() {
        let mut w = Workflow::from_json(json!({
            "nodes": [
                {"id": 1, "type": "Power Lora Loader (rgthree)", "pos": [0, 0], "size": [300, 100],
                 "inputs": [{"name": "model", "type": "MODEL", "link": null}, {"name": "clip", "type": "CLIP", "link": null}],
                 "outputs": [], "widgets_values": [{}, {"type": "PowerLoraLoaderHeaderWidget"},
                    {"on": true, "lora": "a", "strength": 1}, {"on": true, "lora": "b", "strength": 1}, {}, ""]},
                {"id": 2, "type": "KSampler", "pos": [400, 0], "size": [300, 100],
                 "outputs": [{"name": "MODEL", "type": "MODEL", "links": null}], "widgets_values": []}
            ],
            "links": []
        }))
        .unwrap();
        let reg = Registry::default();
        let (nodes, mut links, groups) = scene(&w, &w.root, None, &reg);
        let to = nodes.iter().position(|n| n.id == "1").unwrap();
        let from = nodes.iter().position(|n| n.id == "2").unwrap();
        let lora = &nodes[to];
        assert_eq!(lora.inputs.len(), 4, "model, clip + one socket per LoRA row");
        assert_eq!((lora.inputs[2].label.as_str(), lora.inputs[3].label.as_str()), ("lora_1", "lora_2"));
        // The row's dot hangs on the row itself, so a wire lands exactly where the widget is.
        assert!(lora.widgets.iter().any(|w| w.key == "lora:3" && w.input == Some(3)));
        links.push(Link { from, from_slot: 0, to, to_slot: 3, parent: None });
        sync(&mut w.root, &nodes, &links, &groups);
        let m = w.root.nodes.iter().find(|n| n.id == "1").unwrap();
        assert_eq!(m.inputs.len(), 4, "the wire needs a real input, or the prompt would drop it");
        assert_eq!(m.inputs[3].name, "lora_2");
        assert!(m.inputs[3].link.is_some());
    }

    #[test]
    fn stale_target_slot_follows_the_input_holding_the_link() {
        let mut w = Workflow::from_json(json!({
            "nodes": [
                {"id": 1, "type": "A", "pos": [0, 0], "size": [100, 100], "outputs": [{"name": "s", "type": "STRING", "links": [7]}]},
                {"id": 2, "type": "B", "pos": [200, 0], "size": [100, 100],
                 "inputs": [{"name": "seed", "type": "INT", "link": null}, {"name": "words", "type": "STRING", "link": 7}]}
            ],
            "links": [[7, 1, 0, 2, 0, "STRING"]]
        }))
        .unwrap();
        let (nodes, links, groups) = scene(&w, &w.root, None, &Registry::default());
        assert_eq!(links[0].to_slot, 1);
        sync(&mut w.root, &nodes, &links, &groups);
        let n = w.root.node("2").unwrap();
        assert_eq!((n.inputs[0].link, n.inputs[1].link), (None, Some(7)));
        assert_eq!(w.root.links[&7].target_slot, 1);
    }

    #[test]
    fn lora_rows_edit_in_place() {
        let mut wf = Workflow::from_json(json!({"nodes": [{"id": 1, "type": "Power Lora Loader (rgthree)", "pos": [0, 0], "size": [300, 100],
            "widgets_values": [{}, {"type": "PowerLoraLoaderHeaderWidget"}, {"on": true, "lora": "a", "strength": 1}, {}, ""]}], "links": []})).unwrap();
        assert!(apply_widget(&mut wf, &[], "1", "lora+", Value::Null, "b"));
        let v = wf.root.nodes[0].widgets_values.clone();
        assert_eq!(v.as_array().unwrap().len(), 6);
        assert_eq!(v[3]["lora"], "b");
        assert!(apply_widget(&mut wf, &[], "1", "lora:2", Value::Null, ""));
        assert_eq!(wf.root.nodes[0].widgets_values[2]["lora"], "b");
        assert!(apply_widget(&mut wf, &[], "1", "7", json!(5), ""));
        assert_eq!(wf.root.nodes[0].widgets_values.as_array().unwrap().len(), 8);
    }

    #[test]
    fn controls_bump_seed() {
        let reg = Registry::from_object_info(&json!({"KSampler": {"input": {"required": {"seed": ["INT", {"default": 0, "min": 0, "max": 100}]}}, "output": [], "name": "KSampler", "display_name": "K", "category": "x"}}));
        let mut wf = Workflow::from_json(json!({"nodes": [{"id": 1, "type": "KSampler", "pos": [0, 0], "size": [1, 1], "widgets_values": [5, "increment"]}], "links": []})).unwrap();
        bump_controls(&mut wf, &reg);
        assert_eq!(wf.root.nodes[0].widgets_values, json!([6, "increment"]));
        wf.root.nodes[0].widgets_values = json!([5, "randomize"]);
        bump_controls(&mut wf, &reg);
        assert!(wf.root.nodes[0].widgets_values[0].as_i64().unwrap() <= 100);
    }

    #[test]
    fn view_query_parses_annotation() {
        assert_eq!(image_query("Intosica/a b.png [output]"), "filename=a%20b.png&subfolder=Intosica&type=output");
        assert_eq!(image_query("x.png"), "filename=x.png&subfolder=&type=input");
    }

    #[test]
    fn lora_manager_tags_round_trip() {
        let text = "a girl, <lora:MOSS/x_v1:0.60> <lora:MOSS/y:0.7> car";
        let tags = lm_tags(text);
        assert_eq!(tags, vec![("MOSS/x_v1".to_string(), 0.60), ("MOSS/y".to_string(), 0.7)]);
    }

    #[test]
    fn showtext_lines_flatten() {
        assert_eq!(show_lines(&json!([["Swiss,", "rain"]])), vec!["Swiss,".to_string(), "rain".to_string()]);
        assert_eq!(show_lines(&json!(["one"])), vec!["one".to_string()]);
    }

    #[test]
    fn wildcards_pick_appends_to_prompt() {
        let mut n = workflow::Node {
            id: "1".into(),
            ty: "easy wildcards".into(),
            title: None,
            pos: (0.0, 0.0),
            size: (1.0, 1.0),
            mode: 0,
            inputs: Vec::new(),
            outputs: Vec::new(),
            widgets_values: json!(["start", "Select the LoRA to add to the text", "Select the Wildcard to add to the text", 1, "randomize", false]),
            properties: json!({}),
            color: None,
            bgcolor: None,
            collapsed: false,
            pinned: false,
            shape: 0,
            options: Default::default(),
        };
        let lora = "Select the LoRA to add to the text";
        n.widgets_values[1] = json!("MOSS/x.safetensors");
        picker_append(&mut n, 1, 0, lora);
        assert_eq!(n.widgets_values[0], json!("start<lora:MOSS/x>"));
        assert_eq!(n.widgets_values[1], json!("Select the LoRA to add to the text"));
        n.widgets_values[2] = json!("__detail__");
        picker_append(&mut n, 2, 0, "Select the Wildcard to add to the text");
        assert_eq!(n.widgets_values[2], json!("Select the Wildcard to add to the text"));
        // placeholder pick is a no-op
        picker_append(&mut n, 1, 0, lora);
        assert_eq!(n.widgets_values[0], json!("start<lora:MOSS/x>, __detail__"));
        let opts = |o: &[&str]| Input { name: "x".into(), kind: Kind::Combo(o.iter().map(|s| s.to_string()).collect()), optional: false, opts: json!({}) };
        assert_eq!(picker_placeholder(&opts(&["👤Select the subject add to the text", "a man"])), Some("👤Select the subject add to the text"));
        assert_eq!(picker_placeholder(&opts(&["euler", "dpm"])), None);
        assert_eq!(n.widgets_values[0], json!("start<lora:MOSS/x>, __detail__"));
    }

    #[test]
    fn grow_inputs_adds_slot_and_mirrors_host() {
        let mut w = Workflow::from_json(json!({
            "nodes": [{"id": 5, "type": "sg-uuid", "pos": [0, 0], "inputs": [{"name": "prompt", "type": "STRING", "link": null}], "outputs": []}],
            "links": [],
            "definitions": {"subgraphs": [{
                "id": "sg-uuid", "name": "Inner",
                "nodes": [{"id": 2, "type": "B", "pos": [0, 0],
                           "inputs": [{"name": "image", "type": "IMAGE", "link": 9}], "outputs": []}],
                "links": [{"id": 9, "origin_id": "-10", "origin_slot": 1, "target_id": "2", "target_slot": 0, "type": ""}],
                "inputs": [{"name": "prompt", "type": "STRING", "linkIds": []}],
                "outputs": []
            }]}
        }))
        .unwrap();
        grow_inputs(&mut w, "sg-uuid");
        let sg = &w.subgraphs["sg-uuid"];
        assert_eq!(sg.inputs.len(), 2);
        assert_eq!((sg.inputs[1].name.as_str(), sg.inputs[1].ty.as_str()), ("image", "IMAGE"));
        assert_eq!(sg.graph.links[&9].ty, "IMAGE");
        assert_eq!(w.root.nodes[0].inputs[1].name, "image");
        // A second pass is a no-op.
        grow_inputs(&mut w, "sg-uuid");
        assert_eq!(w.subgraphs["sg-uuid"].inputs.len(), 2);
    }

    #[test]
    fn grow_and_prune_outputs_mirror_instances() {
        let mut w = Workflow::from_json(json!({
            "nodes": [{"id": 5, "type": "sg-uuid", "pos": [0, 0], "inputs": [], "outputs": []}],
            "links": [],
            "definitions": {"subgraphs": [{
                "id": "sg-uuid", "name": "Inner",
                "nodes": [{"id": 2, "type": "B", "pos": [0, 0], "inputs": [],
                           "outputs": [{"name": "IMAGE", "type": "IMAGE", "links": [9]}]}],
                "links": [{"id": 9, "origin_id": "2", "origin_slot": 0, "target_id": "-20", "target_slot": 0, "type": "IMAGE"}],
                "inputs": [], "outputs": []
            }]}
        }))
        .unwrap();
        grow_outputs(&mut w, "sg-uuid");
        assert_eq!(w.subgraphs["sg-uuid"].outputs[0].name, "IMAGE");
        assert_eq!(w.root.nodes[0].outputs[0].ty, "IMAGE");
        let out = w.to_json();
        assert_eq!(out["definitions"]["subgraphs"][0]["outputs"][0]["name"], "IMAGE");
        // Wire cut: the output and the instance socket go again.
        w.subgraphs.get_mut("sg-uuid").unwrap().graph.links.clear();
        sync_io(w.subgraphs.get_mut("sg-uuid").unwrap());
        prune_outputs(&mut w, "sg-uuid");
        assert!(w.subgraphs["sg-uuid"].outputs.is_empty());
        assert!(w.root.nodes[0].outputs.is_empty());
    }

    #[test]
    fn wire_to_output_boundary_survives_sync() {
        let mut w = Workflow::from_json(json!({
            "nodes": [{"id": 5, "type": "sg-uuid", "pos": [0, 0], "inputs": [], "outputs": []}],
            "links": [],
            "definitions": {"subgraphs": [{
                "id": "sg-uuid", "name": "Inner",
                "nodes": [{"id": 2, "type": "B", "pos": [0, 0], "inputs": [],
                           "outputs": [{"name": "IMAGE", "type": "IMAGE", "links": []}]}],
                "links": [], "inputs": [], "outputs": []
            }]}
        }))
        .unwrap();
        let reg = Registry::default();
        let (nodes, mut links, groups) = scene(&w, &w.subgraphs["sg-uuid"].graph, w.subgraphs.get("sg-uuid"), &reg);
        let out = nodes.iter().position(|n| n.io == Some(true)).unwrap();
        let b = nodes.iter().position(|n| n.id == "2").unwrap();
        links.push(canvas::Link { from: b, from_slot: 0, to: out, to_slot: 0, parent: None });
        sync(&mut w.subgraphs.get_mut("sg-uuid").unwrap().graph, &nodes, &links, &groups);
        grow_outputs(&mut w, "sg-uuid");
        sync_io(w.subgraphs.get_mut("sg-uuid").unwrap());
        prune_outputs(&mut w, "sg-uuid");
        assert_eq!(w.subgraphs["sg-uuid"].outputs.len(), 1);
        let (_, links, _) = scene(&w, &w.subgraphs["sg-uuid"].graph, w.subgraphs.get("sg-uuid"), &reg);
        assert_eq!(links.len(), 1);
        // An instance that lost the socket gets it back from the definition.
        w.root.nodes[0].outputs.clear();
        fit_instance_outputs(&mut w);
        assert_eq!(w.root.nodes[0].outputs[0].name, "IMAGE");
    }

    #[test]
    fn subgraph_rows_merge_proxies_and_list_unpromoted_interior_widgets() {
        let reg = Registry::from_object_info(&json!({
            "Loader": {"input": {"required": {"clip_name": [["a.safetensors", "b.safetensors"], {}]}},
                       "output": ["CLIP"], "name": "Loader", "display_name": "Load CLIP"},
            "Sampler": {"input": {"required": {"steps": ["INT", {"default": 20}],
                                               "cfg": ["FLOAT", {"default": 7.0}]}},
                        "output": ["LATENT"], "name": "Sampler", "display_name": "KSampler"}
        }));
        let w = Workflow::from_json(json!({
            "nodes": [{
                "id": 446, "type": "sg", "pos": [0, 0], "size": [200, 200],
                "inputs": [{"name": "clip_name", "type": "COMBO", "link": null, "widget": {"name": "clip_name"}}],
                "outputs": [], "widgets_values": ["b.safetensors"],
                "properties": {"proxyWidgets": [["437", "clip_name"], ["438", "steps"]]}
            }],
            "links": [],
            "definitions": {"subgraphs": [{
                "id": "sg", "name": "Sub",
                "nodes": [
                    {"id": 437, "type": "Loader", "pos": [0, 0],
                     "inputs": [{"name": "clip_name", "type": "COMBO", "link": null, "widget": {"name": "clip_name"}}],
                     "widgets_values": ["a.safetensors"]},
                    {"id": 438, "type": "Sampler", "pos": [0, 0],
                     "inputs": [{"name": "steps", "type": "INT", "link": null, "widget": {"name": "steps"}},
                                {"name": "cfg", "type": "FLOAT", "link": null, "widget": {"name": "cfg"}}],
                     "widgets_values": [20, 7.0]}
                ],
                "links": [[1, -10, 0, 437, 0, "COMBO"]],
                "inputs": [{"name": "clip_name", "type": "COMBO", "linkIds": [1]}],
                "outputs": []
            }]}
        }))
        .unwrap();
        let host = w.root.node("446").unwrap().clone();
        let mut images = Vec::new();
        let rows = build_widgets(&w, &w.root, &host, &reg, &mut images);
        assert_eq!(rows.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["clip_name", "steps"]);
        assert_eq!(rows[0].key, "w:0");
        assert_eq!(rows[0].value, json!("b.safetensors"), "the instance value wins");
        assert_eq!(rows[0].source, "Load CLIP");
        assert_eq!(rows[1].key, "p:438:0");
        assert_eq!(rows[1].source, "KSampler");
        let adv = subgraph_advanced_widgets(&w, &host, &reg);
        assert_eq!(adv.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(), ["cfg"]);
        assert_eq!(adv[0].key, "p:438:1");
        assert!(adv[0].advanced);
        assert_eq!(adv[0].default, json!(7.0));
    }
}
