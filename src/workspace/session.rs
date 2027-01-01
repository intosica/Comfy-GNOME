// SPDX-License-Identifier: GPL-3.0-only
//! Session persistence: open tabs, unsaved drafts and viewports across launches.
//!
//! Mirrors the web UI's `Comfy.Workflow.Persist` (default on): the last tab set is
//! restored, including edits that were never saved. Drafts are plain workflow JSON,
//! so a restored tab is a normal doc (Save writes it back to its file).

use super::{DocRef, Workspace};
use crate::workflow;
use adw::{gio, glib};
use serde_json::{json, Value};
use std::path::PathBuf;
use std::sync::Arc;

/// A tab's workflow: still to be serialised, or the text of the last save.
enum Body {
    Json(Value),
    Text(Arc<str>),
}

/// `session.json` from each tab's header object and workflow text.
fn compose(active: usize, heads: &[String], texts: &[Arc<str>]) -> String {
    let mut out = String::with_capacity(texts.iter().map(|t| t.len() + 200).sum());
    out.push_str(&format!("{{\"version\":1,\"active\":{active},\"tabs\":["));
    for (i, (h, t)) in heads.iter().zip(texts).enumerate() {
        if i > 0 {
            out.push(',');
        }
        out.push_str(&h[..h.len() - 1]); // reopen the header's `}`
        out.push_str(",\"workflow\":");
        out.push_str(t);
        out.push('}');
    }
    out.push_str("]}");
    out
}

fn write(body: &str) -> std::io::Result<()> {
    let p = path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = p.with_extension("json.tmp");
    std::fs::write(&tmp, body)?;
    std::fs::rename(&tmp, &p)
}

fn path() -> PathBuf {
    glib::user_config_dir().join("comfy-gnome").join("session.json")
}

impl Workspace {
    /// Coalesce the burst of changes a drag or a widget edit produces.
    pub(super) fn schedule_session(&self) {
        if !self.persist.get() || self.restoring.get() || self.session_queued.replace(true) {
            return;
        }
        let me = self.clone();
        glib::timeout_add_local(std::time::Duration::from_millis(500), move || {
            me.session_queued.set(false);
            me.save_session();
            glib::ControlFlow::Break
        });
    }

    /// Only the tabs changed since the last save are serialised again; that text and the disk
    /// write happen in a worker. (Every edit used to rewrite every open tab on the UI thread.)
    pub(super) fn save_session(&self) {
        if !self.persist.get() || self.restoring.get() {
            return;
        }
        if self.session_busy.replace(true) {
            // The running write must land first, or an older state could overwrite this one.
            return self.schedule_session();
        }
        let docs = self.docs.borrow().clone();
        let shown = self.tabs.selected_page();
        let active = docs.iter().position(|d| Some(&d.borrow().page) == shown.as_ref()).unwrap_or(0);
        let mut tabs: Vec<(String, Body)> = Vec::with_capacity(docs.len());
        for (i, doc) in docs.iter().enumerate() {
            // Canvas moves/wires live in the canvas until synced. Only the tab on screen can have any.
            if i == active || doc.borrow().session.is_none() {
                self.sync_doc(doc);
                doc.borrow_mut().session = None;
            }
            let d = doc.borrow();
            let (zoom, off) = d.view.unwrap_or_else(|| d.canvas.view());
            let head = json!({"file": d.file, "temp": d.temp, "dirty": d.dirty, "view": [zoom, off.0, off.1]}).to_string();
            let body = match &d.session {
                Some(t) => Body::Text(t.clone()),
                None => Body::Json(d.wf.to_json()),
            };
            tabs.push((head, body));
        }
        let me = self.clone();
        let stamps: Vec<_> = docs.iter().map(|d| (std::rc::Rc::downgrade(d), d.borrow().edits)).collect();
        glib::spawn_future_local(async move {
            let done = gio::spawn_blocking(move || {
                let texts: Vec<Arc<str>> = tabs.iter().map(|(_, b)| match b {
                    Body::Text(t) => t.clone(),
                    Body::Json(v) => v.to_string().into(),
                }).collect();
                let heads: Vec<String> = tabs.into_iter().map(|t| t.0).collect();
                (write(&compose(active, &heads, &texts)), texts)
            })
            .await;
            me.session_busy.set(false);
            let Ok((res, texts)) = done else { return me.append_log("[session] worker panicked") };
            if let Err(e) = res {
                me.append_log(&format!("[session] {e}"));
            }
            for ((doc, edits), t) in stamps.into_iter().zip(texts) {
                if let Some(d) = doc.upgrade().filter(|d| d.borrow().edits == edits) {
                    d.borrow_mut().session = Some(t);
                }
            }
        });
    }

    /// Reopen the saved tab set. Called after settings load, before the blank fallback.
    pub(super) fn restore_session(&self) {
        if !self.persist.get() {
            return;
        }
        let Ok(text) = std::fs::read_to_string(path()) else { return };
        let Ok(v) = serde_json::from_str::<Value>(&text) else {
            self.append_log("[session] ignoring unreadable session.json");
            return;
        };
        let Some(tabs) = v.get("tabs").and_then(Value::as_array) else { return };
        self.restoring.set(true);
        let mut restored: Vec<(DocRef, Option<(f64, f64, f64)>, bool)> = Vec::new();
        for t in tabs {
            let Some(file) = t.get("file").and_then(Value::as_str) else { continue };
            let Some(wfv) = t.get("workflow").cloned() else { continue };
            let Ok(wf) = workflow::Workflow::from_json(wfv) else { continue };
            let temp = t.get("temp").and_then(Value::as_bool).unwrap_or(true);
            let dirty = t.get("dirty").and_then(Value::as_bool).unwrap_or(false);
            let already = self.docs.borrow().iter().find(|d| d.borrow().file == file).cloned();
            self.open_doc(file.to_owned(), wf, temp);
            let doc = already.or_else(|| self.docs.borrow().iter().find(|d| d.borrow().file == file).cloned());
            let Some(doc) = doc else { continue };
            let view = t.get("view").and_then(Value::as_array).and_then(|a| {
                Some((a.first()?.as_f64()?, a.get(1)?.as_f64()?, a.get(2)?.as_f64()?))
            });
            restored.push((doc, view, dirty));
        }
        for (doc, view, dirty) in restored {
            if let Some((z, x, y)) = view {
                doc.borrow_mut().view = Some((z, (x, y)));
            }
            if dirty {
                {
                    let mut d = doc.borrow_mut();
                    d.dirty = true;
                    super::tabmenu::retitle(&d);
                }
            }
        }
        let active = v.get("active").and_then(Value::as_u64).unwrap_or(0) as usize;
        if let Some(doc) = self.docs.borrow().get(active) {
            self.tabs.set_selected_page(&doc.borrow().page);
        }
        self.restoring.set(false);
        if let Some(doc) = self.active_doc() {
            self.show_doc(&doc); // the others when they are looked at
        }
        self.append_log(&format!("[session] restored {} tab(s)", self.docs.borrow().len()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn composed_session_is_valid_json() {
        let heads: Vec<String> = ["a \"b\".json", "c"].iter().map(|f| json!({"file": f, "temp": true, "dirty": false, "view": [1.0, 2.5, 3.0]}).to_string()).collect();
        let texts: Vec<Arc<str>> = vec!["{\"nodes\":[]}".into(), "{\"nodes\":[1]}".into()];
        let v: Value = serde_json::from_str(&compose(1, &heads, &texts)).unwrap();
        assert_eq!(v["active"], 1);
        assert_eq!(v["tabs"][0]["file"], "a \"b\".json");
        assert_eq!(v["tabs"][1]["workflow"]["nodes"][0], 1);
        assert_eq!(v["tabs"][1]["view"][1], 2.5);
    }
}
