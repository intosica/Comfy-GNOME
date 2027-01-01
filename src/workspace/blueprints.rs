// SPDX-License-Identifier: GPL-3.0-only
//! Subgraph library (frontend `subgraphStore.ts`): the user's saved subgraphs (`subgraphs/` in the
//! ComfyUI user folder, shared with the web UI) and the ones ComfyUI and node packs ship. They sit
//! in the node registry, so every search and the Node Library find them like any node.

use super::*;
use crate::nodesearch::source::BLUEPRINT_CATEGORY;
use crate::registry::{Blueprint, BLUEPRINT_PREFIX};

/// `Doc::file` of a blueprint opened for editing: saving writes it back to the library.
pub(super) const DOC_PREFIX: &str = "blueprint:";

/// Read the library off the backend. Slow (a request per file): call it from a worker.
fn fetch(c: &api::Client) -> (Vec<Blueprint>, Vec<String>) {
    let (mut out, mut errors) = (Vec::new(), Vec::new());
    // Shipped ones first: a user's subgraph of the same name wins.
    match c.get("/api/global_subgraphs") {
        Ok(v) => {
            for (id, e) in v.as_object().into_iter().flatten() {
                let info = &e["info"];
                let has = |k: &str| info[k].as_array().is_some_and(|a| !a.is_empty());
                let local = info["includeOnDistributions"].as_array().is_some_and(|a| a.iter().any(|d| d == "local"));
                if has("requiresCustomNodes") || (has("includeOnDistributions") && !local) {
                    continue;
                }
                let name = e["name"].as_str().unwrap_or("Subgraph");
                let wf = c.get(&format!("/api/global_subgraphs/{}", api::percent_encode(id))).and_then(|d| {
                    d["data"].as_str().ok_or_else(|| "no data".to_owned()).and_then(|t| serde_json::from_str::<Value>(t).map_err(|e| e.to_string()))
                });
                match wf.and_then(|w| Blueprint::new(name, w, None, info).ok_or_else(|| "not a subgraph blueprint".into())) {
                    Ok(b) => out.push(b),
                    Err(e) => errors.push(format!("{name}: {e}")),
                }
            }
        }
        Err(e) if e.starts_with("HTTP 404") => {} // older ComfyUI
        Err(e) => errors.push(e),
    }
    match c.userdata_list("subgraphs") {
        Ok(files) => {
            for f in files.into_iter().filter(|f| f.ends_with(".json")) {
                let name = tabmenu::stem(&f);
                let wf = c.userdata_get(&format!("subgraphs/{f}")).and_then(|t| serde_json::from_str::<Value>(&t).map_err(|e| e.to_string()));
                match wf.and_then(|w| Blueprint::new(&name, w, Some(f.clone()), &Value::Null).ok_or_else(|| "not a subgraph blueprint".into())) {
                    Ok(b) => {
                        out.retain(|o| o.name != b.name);
                        out.push(b);
                    }
                    Err(e) => errors.push(format!("{f}: {e}")),
                }
            }
        }
        Err(e) if e.starts_with("HTTP 404") => {} // nothing saved yet
        Err(e) => errors.push(e),
    }
    (out, errors)
}

/// A file name for blueprint `name`: a slash would make a folder.
fn file_name(name: &str) -> String {
    format!("{}.json", name.trim().replace(['/', '\\'], "-"))
}

impl Workspace {
    /// Load the subgraph library into the registry (after `/object_info`, and after changes to it).
    pub(super) fn load_blueprints(&self) {
        let Some(c) = self.client.borrow().clone() else { return };
        let me = self.clone();
        glib::spawn_future_local(async move {
            let Ok((list, errors)) = gio::spawn_blocking(move || fetch(&c)).await else { return me.append_log("[subgraphs] worker panicked") };
            let own = list.iter().filter(|b| b.file.is_some()).count();
            me.append_log(&format!("Loaded {} subgraph blueprints ({own} of your own)", list.len()));
            errors.iter().for_each(|e| me.append_log(&format!("[subgraphs] {e}")));
            me.registry.borrow_mut().set_blueprints(list);
        });
    }

    /// Add blueprint `ty` to the graph on screen; the new node's id.
    pub(super) fn insert_blueprint(&self, doc: &DocRef, ty: &str, pos: (f64, f64)) -> Option<String> {
        let bp = self.registry.borrow().blueprints.get(ty).cloned()?;
        self.sync_doc(doc);
        let res = {
            let mut d = doc.borrow_mut();
            let path = d.path.last().cloned();
            d.wf.insert_blueprint(path.as_deref(), &bp.wf, &bp.name, pos)
        };
        match res {
            Ok(id) => {
                self.refresh_doc(doc);
                doc.borrow().canvas.select(&[id.clone()]);
                self.set_dirty(doc, true);
                self.append_log(&format!("added subgraph {}", bp.name));
                Some(id)
            }
            Err(e) => {
                self.append_log(&format!("[subgraphs] {}: {e}", bp.name));
                None
            }
        }
    }

    /// "Add Subgraph to Library": save subgraph node `id` under a name asked for.
    pub(super) fn publish_subgraph(&self, doc: &DocRef, id: &str) {
        self.sync_doc(doc);
        let title = {
            let d = doc.borrow();
            let Some(n) = graph_ref(&d).node(id) else { return };
            let Some(sg) = d.wf.subgraphs.get(&n.ty) else { return self.append_log("[subgraphs] select one subgraph node first") };
            n.title.clone().filter(|t| !t.is_empty()).unwrap_or_else(|| sg.name.clone())
        };
        let (me, doc, id) = (self.clone(), doc.clone(), id.to_owned());
        self.name_dialog("Save Subgraph to Library", "Save", &title, move |name| {
            let bp = {
                let d = doc.borrow();
                d.wf.to_blueprint(d.path.last().map(String::as_str), &id, &name)
            };
            let bp = match bp {
                Ok(b) => b,
                Err(e) => return me.append_log(&format!("[subgraphs] {e}")),
            };
            let taken = me.registry.borrow().blueprints.values().any(|b| b.file.is_some() && b.name.eq_ignore_ascii_case(&name));
            if !taken {
                return me.store_blueprint(&name, bp, None);
            }
            let dlg = adw::AlertDialog::builder().heading("Overwrite existing blueprint?").body(format!("“{name}” is already in your library. Saving replaces it.")).close_response("cancel").build();
            dlg.add_responses(&[("cancel", "Cancel"), ("ok", "Overwrite")]);
            dlg.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
            let me2 = me.clone();
            dlg.connect_response(None, move |_, r| {
                if r == "ok" {
                    me2.store_blueprint(&name, bp.clone(), None);
                }
            });
            dlg.present(Some(&me.root));
        });
    }

    /// Write blueprint `name` to the library and make it searchable.
    fn store_blueprint(&self, name: &str, bp: Value, done: Option<Rc<dyn Fn(bool)>>) {
        let finish = move |ok: bool| done.iter().for_each(|f| f(ok));
        let Some(c) = self.client.borrow().clone() else {
            self.append_log("[subgraphs] not connected");
            return finish(false);
        };
        // Overwriting keeps the file an existing entry came from (its name may be in a folder).
        let old = self.registry.borrow().blueprints.values().find(|b| b.file.is_some() && b.name.eq_ignore_ascii_case(name)).and_then(|b| b.file.clone());
        let (file, name, me) = (old.unwrap_or_else(|| file_name(name)), name.to_owned(), self.clone());
        glib::spawn_future_local(async move {
            let (f, body) = (file.clone(), bp.to_string());
            match gio::spawn_blocking(move || c.userdata_put(&format!("subgraphs/{f}"), body.as_bytes())).await {
                Ok(Ok(())) => {
                    if let Some(b) = Blueprint::new(&tabmenu::stem(&file), bp, Some(file), &Value::Null) {
                        me.registry.borrow_mut().add_blueprint(b);
                    }
                    me.append_log(&format!("[subgraphs] saved “{name}”: find it in the node search under {BLUEPRINT_CATEGORY}"));
                    finish(true);
                }
                Ok(Err(e)) => {
                    me.append_log(&format!("[subgraphs] {e}"));
                    finish(false);
                }
                Err(_) => finish(false),
            }
        });
    }

    /// Open one of the user's blueprints in a tab; Save writes it back.
    fn edit_blueprint(&self, ty: &str) {
        let Some(bp) = self.registry.borrow().blueprints.get(ty).cloned() else { return };
        match workflow::Workflow::from_json((*bp.wf).clone()) {
            Ok(wf) => {
                let inner = wf.root.nodes.first().map(|n| n.ty.clone()).filter(|t| wf.subgraphs.contains_key(t));
                self.open_doc(format!("{DOC_PREFIX}{}.json", bp.name), wf, false);
                // Straight inside, like the web UI: the outer level is only a frame.
                if let (Some(doc), Some(inner)) = (self.active_doc(), inner) {
                    if doc.borrow().path.is_empty() {
                        doc.borrow_mut().path.push(inner);
                        self.render_doc(&doc);
                        self.rebase(&doc);
                    }
                }
            }
            Err(e) => self.append_log(&format!("[subgraphs] {e}")),
        }
    }

    /// Save of a tab opened by [`Self::edit_blueprint`].
    pub(super) fn save_blueprint_doc(&self, doc: &DocRef, done: Option<Rc<dyn Fn(bool)>>) {
        self.sync_doc(doc);
        let res = {
            let d = doc.borrow();
            let name = tabmenu::stem(d.file.trim_start_matches(DOC_PREFIX));
            match &d.wf.root.nodes[..] {
                [n] if d.wf.subgraphs.contains_key(&n.ty) => d.wf.to_blueprint(None, &n.id, &name).map(|b| (name, b)),
                _ => Err("a blueprint's outer level must hold exactly one subgraph node".to_owned()),
            }
        };
        match res {
            Ok((name, bp)) => {
                let (me, doc) = (self.clone(), doc.clone());
                self.store_blueprint(&name, bp, Some(Rc::new(move |ok| {
                    if ok {
                        me.set_dirty(&doc, false);
                    }
                    done.iter().for_each(|f| f(ok));
                })));
            }
            Err(e) => {
                self.append_log(&format!("[subgraphs] not saved: {e}"));
                done.iter().for_each(|f| f(false));
            }
        }
    }

    fn delete_blueprint(&self, ty: &str, after: Rc<dyn Fn()>) {
        let Some(bp) = self.registry.borrow().blueprints.get(ty).cloned() else { return };
        let Some(file) = bp.file.clone() else { return };
        let dlg = adw::AlertDialog::builder().heading("Delete blueprint?").body(format!("“{}” is permanently removed from your library. Workflows that use it keep their own copy.", bp.name)).close_response("cancel").build();
        dlg.add_responses(&[("cancel", "Cancel"), ("ok", "Delete")]);
        dlg.set_response_appearance("ok", adw::ResponseAppearance::Destructive);
        let (me, ty) = (self.clone(), ty.to_owned());
        dlg.connect_response(None, move |_, r| {
            let Some(c) = me.client.borrow().clone().filter(|_| r == "ok") else { return };
            let (me, ty, file, after) = (me.clone(), ty.clone(), file.clone(), after.clone());
            glib::spawn_future_local(async move {
                match gio::spawn_blocking(move || c.userdata_delete(&format!("subgraphs/{file}"))).await {
                    Ok(Ok(())) => {
                        me.registry.borrow_mut().remove_blueprint(&ty);
                        me.append_log("[subgraphs] deleted");
                        after();
                    }
                    Ok(Err(e)) => me.append_log(&format!("[subgraphs] {e}")),
                    Err(_) => {}
                }
            });
        });
        dlg.present(Some(&self.root));
    }

    /// Right-click menu of one of the user's blueprints in a list of nodes: Edit, Delete. `before`
    /// runs when an entry is picked (close the search), `after` when the library changed.
    pub(super) fn blueprint_menu(&self, w: &impl IsA<gtk::Widget>, ty: &str, before: Rc<dyn Fn()>, after: Rc<dyn Fn()>) {
        if !ty.starts_with(BLUEPRINT_PREFIX) || self.registry.borrow().blueprints.get(ty).is_none_or(|b| b.file.is_none()) {
            return;
        }
        let click = gtk::GestureClick::builder().button(gtk::gdk::BUTTON_SECONDARY).build();
        let (me, ty, w2) = (self.clone(), ty.to_owned(), w.clone().upcast::<gtk::Widget>());
        click.connect_pressed(move |g, _, x, y| {
            g.set_state(gtk::EventSequenceState::Claimed);
            let (m1, t1, b1) = (me.clone(), ty.clone(), before.clone());
            let (m2, t2, a2) = (me.clone(), ty.clone(), after.clone());
            me.show_menu(&w2, x, y, vec![
                item_i("cg-document-edit-symbolic", "Edit Blueprint", true, move || {
                    b1();
                    m1.edit_blueprint(&t1);
                }),
                danger("Delete Blueprint…", move || m2.delete_blueprint(&t2, a2.clone())),
            ]);
        });
        w.add_controller(click);
    }

    /// Is node `id` a subgraph (the toolbar offers to save it)?
    pub(super) fn is_subgraph(&self, doc: &DocRef, id: &str) -> bool {
        let d = doc.borrow();
        graph_ref(&d).node(id).is_some_and(|n| d.wf.subgraphs.contains_key(&n.ty))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn file_names_stay_in_the_library_folder() {
        assert_eq!(file_name(" Model - <(1)> Normal | <(2)> INT8 "), "Model - <(1)> Normal | <(2)> INT8.json");
        assert_eq!(file_name("../a/b"), "..-a-b.json");
    }

    #[test]
    fn blueprints_are_found_by_search() {
        let bp = serde_json::json!({
            "nodes": [{"id": 1, "type": "s", "pos": [0, 0], "size": [1, 1], "outputs": [{"name": "MODEL", "type": "MODEL"}]}],
            "definitions": {"subgraphs": [{"id": "s", "name": "x", "nodes": [], "links": []}]},
            "extra": {"BlueprintSearchAliases": ["quantised"]}
        });
        let mut reg = registry::Registry::from_object_info(&serde_json::json!({"KSampler": {"input": {}, "output": ["LATENT"], "category": "sampling", "python_module": "nodes"}}));
        let mk = |f: Option<&str>| Blueprint::new("Model - <(1)> Normal | <(2)> INT8", bp.clone(), f.map(str::to_owned), &Value::Null).unwrap();
        reg.set_blueprints(vec![mk(Some("a.json"))]);
        for q in ["int8", "Model normal", "quantised"] {
            let r = crate::nodesearch::search_results(&reg, q, &[]);
            assert_eq!(r.first().map(|d| d.display_name.as_str()), Some("Model - <(1)> Normal | <(2)> INT8"), "{q}");
        }
        let d = &reg.nodes[&format!("{BLUEPRINT_PREFIX}Model - <(1)> Normal | <(2)> INT8")];
        assert_eq!(d.category, "Subgraph Blueprints/User");
        assert_eq!(d.outputs, [("MODEL".to_owned(), "MODEL".to_owned())]);
        // Reloading replaces, never duplicates.
        reg.set_blueprints(vec![mk(None)]);
        assert_eq!((reg.blueprints.len(), reg.order.len()), (1, 2));
        reg.set_blueprints(vec![]);
        assert!(crate::nodesearch::search_results(&reg, "int8", &[]).is_empty());
    }
}
