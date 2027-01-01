// SPDX-License-Identifier: GPL-3.0-only
//! Subgraph blueprints: a saved subgraph is a tiny workflow holding one instance node plus the
//! definitions it needs (frontend `subgraphStore.ts`). Here: insert one, and make one.

use super::*;

/// Every definition reachable from node type `ty`, itself first.
fn needed<'a>(defs: &'a [Value], ty: &str) -> Vec<&'a Value> {
    let find = |id: &str| defs.iter().find(|d| d["id"].as_str() == Some(id));
    let mut out: Vec<&Value> = find(ty).into_iter().collect();
    let mut at = 0;
    while at < out.len() {
        for n in out[at]["nodes"].as_array().into_iter().flatten() {
            if let Some(d) = n["type"].as_str().and_then(find) {
                if !out.iter().any(|o| o["id"] == d["id"]) {
                    out.push(d);
                }
            }
        }
        at += 1;
    }
    out
}

fn defs(v: &Value) -> &[Value] {
    v["definitions"]["subgraphs"].as_array().map_or(&[], Vec::as_slice)
}

/// The instance node of blueprint `bp` and the definition it stands for.
pub fn parts(bp: &Value) -> Option<(&Value, &Value)> {
    let n = bp["nodes"].as_array()?.first()?;
    Some((n, defs(bp).iter().find(|d| d["id"] == n["type"])?))
}

impl Workflow {
    /// Add blueprint `bp`, called `name`, to the graph at `path`; the new node's id. Its
    /// definitions get fresh ids, so editing this copy never changes another one.
    pub fn insert_blueprint(&mut self, path: Option<&str>, bp: &Value, name: &str, pos: (f64, f64)) -> Result<String, String> {
        let (node, top) = parts(bp).ok_or("not a subgraph blueprint")?;
        let mut node = node.clone();
        let mut fresh: Vec<Value> = needed(defs(bp), top["id"].as_str().unwrap_or_default()).into_iter().cloned().collect();
        let ids: HashMap<String, String> = fresh.iter().filter_map(|d| Some((d["id"].as_str()?.to_owned(), fresh_uuid()))).collect();
        let remap = |v: &mut Value| {
            if let Some(id) = v.as_str().and_then(|t| ids.get(t)) {
                *v = Value::from(id.as_str());
            }
        };
        fresh[0]["name"] = Value::from(name);
        for d in &mut fresh {
            remap(&mut d["id"]);
            for n in d["nodes"].as_array_mut().into_iter().flatten() {
                remap(&mut n["type"]);
            }
        }
        remap(&mut node["type"]);
        // All parsed before anything is added: a broken file must not leave half of itself behind.
        let parsed: Vec<(String, Subgraph)> = fresh.iter().map(parse_subgraph).collect::<Option<_>>().ok_or("unreadable subgraph definition")?;
        let g = match path {
            Some(p) => &mut self.subgraphs.get_mut(p).ok_or("graph not found")?.graph,
            None => &mut self.root,
        };
        let id = g.next_id();
        node["id"] = id.parse::<i64>().map_or_else(|_| Value::from(id.as_str()), Value::from);
        node["pos"] = serde_json::json!([pos.0, pos.1]);
        node["title"] = Value::from(name);
        for i in node["inputs"].as_array_mut().into_iter().flatten() {
            i["link"] = Value::Null;
        }
        for o in node["outputs"].as_array_mut().into_iter().flatten() {
            o["links"] = Value::Array(Vec::new());
        }
        g.nodes.push(parse_node(&node).ok_or("unreadable blueprint node")?);
        // The stored JSON too: it keeps what the model does not track (slot labels …).
        let nodes = match path {
            Some(p) => self.raw["definitions"]["subgraphs"].as_array_mut().and_then(|a| a.iter_mut().find(|d| d["id"].as_str() == Some(p))).and_then(|d| d["nodes"].as_array_mut()),
            None => self.raw["nodes"].as_array_mut(),
        };
        if let Some(a) = nodes {
            a.retain(|n| id_of(&n["id"]).as_deref() != Some(id.as_str())); // a deleted node's leftovers
            a.push(node);
        }
        if !self.raw["definitions"]["subgraphs"].is_array() {
            self.raw["definitions"]["subgraphs"] = Value::Array(Vec::new());
        }
        if let Some(a) = self.raw["definitions"]["subgraphs"].as_array_mut() {
            a.extend(fresh);
        }
        self.subgraphs.extend(parsed);
        Ok(id)
    }

    /// The subgraph node `id` (graph at `path`) as a blueprint file called `name`.
    pub fn to_blueprint(&self, path: Option<&str>, id: &str, name: &str) -> Result<Value, String> {
        let all = self.to_json();
        let nodes = match path {
            Some(p) => defs(&all).iter().find(|d| d["id"].as_str() == Some(p)).map(|d| &d["nodes"]),
            None => Some(&all["nodes"]),
        };
        let mut node = nodes.and_then(Value::as_array).and_then(|a| a.iter().find(|n| id_of(&n["id"]).as_deref() == Some(id))).cloned().ok_or("node not found")?;
        let mut used: Vec<Value> = needed(defs(&all), node["type"].as_str().unwrap_or_default()).into_iter().cloned().collect();
        let top = used.first_mut().ok_or("not a subgraph")?;
        top["name"] = Value::from(name);
        node["title"] = Value::from(name);
        for i in node["inputs"].as_array_mut().into_iter().flatten() {
            i["link"] = Value::Null;
        }
        for o in node["outputs"].as_array_mut().into_iter().flatten() {
            o["links"] = Value::Array(Vec::new());
        }
        // Description and search aliases live on the file, not on the definition.
        let mut extra = serde_json::Map::new();
        if let Some(e) = top.get_mut("extra").and_then(Value::as_object_mut) {
            for k in e.keys().filter(|k| *k != "workflowRendererVersion").cloned().collect::<Vec<_>>() {
                extra.extend(e.remove(&k).map(|v| (k, v)));
            }
        }
        Ok(serde_json::json!({
            "revision": 0,
            "last_node_id": node["id"],
            "last_link_id": 0,
            "nodes": [node],
            "links": [],
            "version": 0.4,
            "definitions": { "subgraphs": used },
            "extra": extra,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Outer subgraph "o" holding an instance of inner subgraph "i", plus one unrelated definition.
    fn wf() -> Workflow {
        Workflow::from_json(serde_json::json!({
            "nodes": [
                {"id": 1, "type": "A", "pos": [0, 0], "size": [100, 50], "outputs": [{"name": "m", "type": "MODEL", "links": [5]}]},
                {"id": 7, "type": "o", "pos": [9, 9], "size": [300, 80], "title": "Loader", "properties": {"proxyWidgets": [["3", "seed"]]},
                 "inputs": [{"name": "model", "type": "MODEL", "link": 5}], "outputs": [{"name": "x", "label": "MODEL", "type": "MODEL", "links": []}]}
            ],
            "links": [[5, 1, 0, 7, 0, "MODEL"]],
            "definitions": {"subgraphs": [
                {"id": "z", "name": "unrelated", "nodes": [], "links": []},
                {"id": "o", "name": "Outer", "nodes": [{"id": 3, "type": "i", "pos": [0, 0], "size": [10, 10]}], "links": [], "extra": {"BlueprintDescription": "hi", "workflowRendererVersion": "LG"}},
                {"id": "i", "name": "Inner", "nodes": [{"id": 4, "type": "KSampler", "pos": [0, 0], "size": [10, 10]}], "links": []}
            ]}
        }))
        .unwrap()
    }

    #[test]
    fn a_blueprint_is_self_contained() {
        let bp = wf().to_blueprint(None, "7", "My Loader").unwrap();
        let ids: Vec<&str> = defs(&bp).iter().filter_map(|d| d["id"].as_str()).collect();
        assert_eq!(ids, ["o", "i"], "nested definition included, unrelated one not");
        assert_eq!((bp["nodes"].as_array().unwrap().len(), &bp["nodes"][0]["title"], &defs(&bp)[0]["name"]), (1, &"My Loader".into(), &"My Loader".into()));
        assert!(bp["nodes"][0]["inputs"][0]["link"].is_null());
        assert_eq!(bp["extra"], serde_json::json!({"BlueprintDescription": "hi"}));
        assert_eq!(defs(&bp)[0]["extra"], serde_json::json!({"workflowRendererVersion": "LG"}));
        assert!(wf().to_blueprint(None, "1", "x").is_err(), "a plain node is no subgraph");
    }

    #[test]
    fn inserted_twice_gives_independent_copies() {
        let bp = wf().to_blueprint(None, "7", "My Loader").unwrap();
        let mut w = Workflow::from_json(serde_json::json!({"nodes": [], "links": []})).unwrap();
        let a = w.insert_blueprint(None, &bp, "My Loader", (10.0, 20.0)).unwrap();
        let b = w.insert_blueprint(None, &bp, "My Loader", (30.0, 20.0)).unwrap();
        let ty = |w: &Workflow, id: &str| w.root.node(id).unwrap().ty.clone();
        assert_ne!(ty(&w, &a), ty(&w, &b));
        assert_eq!(w.subgraphs.len(), 4);
        // Survives saving; the nested instance points at its own copy; labels are kept.
        let v = w.to_json();
        let back = Workflow::from_json(v.clone()).unwrap();
        for id in [&a, &b] {
            let inner = &back.subgraphs[&ty(&back, id)].graph.nodes[0].ty;
            assert_eq!(back.subgraphs[inner].name, "Inner");
        }
        assert_eq!(v["nodes"][0]["outputs"][0]["label"], "MODEL");
        assert_eq!(v["nodes"][1]["pos"], serde_json::json!([30.0, 20.0]));
        assert_eq!(v["nodes"][0]["properties"]["proxyWidgets"][0][1], "seed");
        // Into a subgraph as well.
        let host = ty(&w, &a);
        let c = w.insert_blueprint(Some(&host), &bp, "In", (0.0, 0.0)).unwrap();
        assert!(Workflow::from_json(w.to_json()).unwrap().subgraphs[&host].graph.node(&c).is_some());
    }

    #[test]
    fn broken_files_change_nothing() {
        let mut w = Workflow::from_json(serde_json::json!({"nodes": [], "links": []})).unwrap();
        for bad in [serde_json::json!({}), serde_json::json!({"nodes": [{"id": 1, "type": "gone"}], "definitions": {"subgraphs": []}})] {
            assert!(w.insert_blueprint(None, &bad, "x", (0.0, 0.0)).is_err());
        }
        assert!(w.root.nodes.is_empty() && w.subgraphs.is_empty());
    }
}
