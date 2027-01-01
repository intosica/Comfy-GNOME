// SPDX-License-Identifier: GPL-3.0-only
//! Pictures in and out of the app: clipboard paste / copy, and drags to other nodes and other
//! programs.
//!
//! Every drag offers the real file (`GdkFileList`, i.e. `text/uri-list` plus the file-transfer
//! portal for sandboxed targets), which is what file managers, browsers, editors and chat apps
//! take. Our own drop targets look at [`local`] instead: the backend's `/view` query says more
//! than a path, and tells a drag from a node apart from a file dropped in.

use super::*;
use gtk::gdk;
use std::path::{Path, PathBuf};

/// Longest side of the picture under the pointer while dragging.
const GHOST: f64 = 96.0;
/// Image types asked for when pasting, best first.
const PASTE_MIMES: [&str; 5] = ["image/png", "image/webp", "image/jpeg", "image/gif", "image/bmp"];
/// Marks our own node copy on the system clipboard, so the newest copy wins on Ctrl+V.
const NODES_MIME: &str = "application/x-comfy-gnome-nodes";

/// What is being dragged out of this app right now.
#[derive(Clone, Default)]
pub(crate) struct Dragged {
    pub name: String,
    /// `/view` query, for pictures that live on the backend.
    pub query: Option<String>,
    /// Files on disk (media browser).
    pub paths: Vec<PathBuf>,
    /// Canvas node the picture was taken from.
    pub node: Option<String>,
}

thread_local!(static LOCAL: RefCell<Option<Dragged>> = const { RefCell::new(None) });

/// The drag in progress if it started in this app (still set while its drop is delivered).
pub(crate) fn local() -> Option<Dragged> {
    LOCAL.with_borrow(Clone::clone)
}

/// `p` drawn at thumbnail size: the icon that follows the pointer. A texture used directly would
/// be painted at its full resolution.
pub(super) fn ghost(p: &impl IsA<gdk::Paintable>) -> Option<gdk::Paintable> {
    let p = p.upcast_ref::<gdk::Paintable>();
    let (w, h) = (f64::from(p.intrinsic_width()), f64::from(p.intrinsic_height()));
    if w < 1.0 || h < 1.0 {
        return None;
    }
    let (w, h) = fit_in(w, h, GHOST);
    let s = gtk::Snapshot::new();
    match p.downcast_ref::<gdk::Texture>() {
        Some(t) => s.append_scaled_texture(t, gtk::gsk::ScalingFilter::Trilinear, &gtk::graphene::Rect::new(0.0, 0.0, w as f32, h as f32)),
        None => p.snapshot(&s, w, h),
    }
    s.to_paintable(Some(&gtk::graphene::Size::new(w as f32, h as f32)))
}

/// `w`×`h` scaled down (never up) to at most `max` a side.
fn fit_in(w: f64, h: f64, max: f64) -> (f64, f64) {
    let k = (max / w).min(max / h).min(1.0);
    ((w * k).max(1.0), (h * k).max(1.0))
}

/// `filename`, `subfolder`, `type` of a `/view` query.
fn view_parts(query: &str) -> Option<(String, String, String)> {
    let get = |k: &str| {
        query.split('&').find_map(|p| p.strip_prefix(k)?.strip_prefix('=')).map(|v| glib::Uri::unescape_string(v, None::<&str>).map(|s| s.to_string()).unwrap_or_default())
    };
    let name = get("filename").filter(|n| !n.is_empty())?;
    let kind = get("type").filter(|k| !k.is_empty()).unwrap_or_else(|| "output".into());
    Some((name, get("subfolder").unwrap_or_default(), kind))
}

/// The file behind a `/view` query below the ComfyUI folder. Nothing outside it: names come
/// from the backend, and `..` in one must not reach other files.
fn local_file(root: &Path, query: &str) -> Option<PathBuf> {
    let (name, sub, kind) = view_parts(query)?;
    let plain = |p: &str| Path::new(p).components().all(|c| matches!(c, std::path::Component::Normal(_)));
    if !plain(&name) || !plain(&sub) || !plain(&kind) {
        return None;
    }
    Some(root.join(kind).join(sub).join(name)).filter(|p| p.is_file())
}

/// Clipboard: the backend's full-size picture, not the preview encoding some keys ask for.
fn full_query(key: &str) -> String {
    key.split('&').filter(|p| !p.starts_with("preview=")).collect::<Vec<_>>().join("&")
}

impl Workspace {
    /// Path of the picture behind `query`: the original where we can see it, else a copy that is
    /// being fetched into the cache (there well before a drag reaches its target).
    fn drag_file(&self, name: &str, query: &str) -> Option<PathBuf> {
        if let Some(p) = query.strip_prefix("file:") {
            return Some(p.into());
        }
        if let Some(p) = self.root_dir.borrow().as_ref().and_then(|r| local_file(r, query)) {
            return Some(p);
        }
        let client = self.client.borrow().clone()?;
        let tag = {
            use std::hash::{Hash, Hasher};
            let mut h = std::collections::hash_map::DefaultHasher::new();
            query.hash(&mut h);
            h.finish()
        };
        // One folder per query keeps the picture's own file name for whoever receives it.
        let dir = glib::user_cache_dir().join("comfy-gnome").join("drag").join(format!("{tag:016x}"));
        let file = dir.join(name.rsplit(['/', '\\']).next().filter(|n| !n.is_empty() && *n != "..").unwrap_or("image.png"));
        let (q, out, me) = (full_query(query), file.clone(), self.clone());
        glib::spawn_future_local(async move {
            let got = gio::spawn_blocking(move || {
                let b = client.view_query(&q)?;
                // Renamed into place: a target never sees half a file.
                let part = out.with_extension("part");
                std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&part, b)).and_then(|_| std::fs::rename(&part, &out)).map_err(|e| e.to_string())?;
                prune_drags(dir.parent());
                Ok::<_, String>(())
            });
            if let Ok(Err(e)) = got.await {
                me.append_log(&format!("[drag] {e}"));
            }
        });
        Some(file)
    }

    /// A drag source for pictures. `pick` says what is under the press (canvas: maybe nothing)
    /// and the paintable to shrink into the icon.
    pub(super) fn picture_source(&self, pick: impl Fn(f64, f64) -> Option<(Dragged, Option<gdk::Paintable>)> + 'static) -> gtk::DragSource {
        let src = gtk::DragSource::builder().actions(gdk::DragAction::COPY).build();
        let me = self.clone();
        src.connect_prepare(move |s, x, y| {
            let (d, icon) = pick(x, y)?;
            let mut paths = d.paths.clone();
            if let Some(q) = &d.query {
                paths.push(me.drag_file(&d.name, q)?);
            }
            let files: Vec<gio::File> = paths.iter().map(gio::File::for_path).collect();
            if files.is_empty() {
                return None;
            }
            if let Some(g) = icon.and_then(|i| ghost(&i)) {
                s.set_icon(Some(&g), g.intrinsic_width() / 2, g.intrinsic_height() / 2);
            }
            LOCAL.set(Some(d));
            Some(gdk::ContentProvider::for_value(&gdk::FileList::from_array(&files).to_value()))
        });
        src.connect_drag_end(|_, _, _| LOCAL.set(None));
        src
    }

    /// One of our own pictures dropped on the canvas at `pos`.
    pub(super) fn drop_local(&self, d: Dragged, pos: (f64, f64)) {
        if let Some(from) = &d.node {
            // Out of a node: only another node's picture slot takes it. A press that slipped a few
            // pixels must not open tabs or scatter Load Image nodes.
            if self.upload_target(pos).is_none_or(|t| t.1 == *from) {
                return;
            }
        }
        if let Some(q) = d.query {
            match q.strip_prefix("file:") {
                Some(p) => self.open_dropped_at(&gio::File::for_path(p), pos),
                None => self.drop_backend_image(d.name, q, pos),
            }
        }
        for p in d.paths {
            self.open_dropped_at(&gio::File::for_path(p), pos);
        }
    }

    /// Put the full-size picture behind a `/view` key (or `file:` path) on the system clipboard.
    pub(super) fn copy_image(&self, key: &str) {
        let (client, key, me) = (self.client.borrow().clone(), full_query(key), self.clone());
        glib::spawn_future_local(async move {
            let got = gio::spawn_blocking(move || {
                let b = fetch_media(client.as_ref(), &key)?;
                gdk::Texture::from_bytes(&glib::Bytes::from_owned(b)).map_err(|e| e.to_string())
            });
            match got.await {
                Ok(Ok(t)) => me.copy_texture(&t),
                Ok(Err(e)) => me.append_log(&format!("[image] copy failed: {e}")),
                Err(_) => {}
            }
        });
    }

    pub(super) fn copy_texture(&self, t: &gdk::Texture) {
        self.root.clipboard().set_texture(t);
        self.append_log("[image] copied to the clipboard");
    }

    /// Nodes were copied: they are now the newest thing on the clipboard.
    pub(super) fn claim_clipboard(&self) {
        let p = gdk::ContentProvider::for_bytes(NODES_MIME, &glib::Bytes::from_static(b"nodes"));
        if let Err(e) = self.root.clipboard().set_content(Some(&p)) {
            self.append_log(&format!("[clipboard] {e}"));
        }
    }

    /// The system clipboard holds a picture (or copied files), newer than any copied nodes.
    pub(super) fn clipboard_has_image(&self) -> bool {
        let f = self.root.clipboard().formats();
        !f.contain_mime_type(NODES_MIME)
            && (f.contains_type(gdk::Texture::static_type()) || f.contains_type(gdk::FileList::static_type()) || f.mime_types().iter().any(|m| m.starts_with("image/") || m == "text/uri-list"))
    }

    /// Paste the clipboard's picture(s): into `node` when given, else into the selected node if it
    /// loads pictures, else as new Load Image nodes at `at` (frontend `usePaste`).
    pub(super) fn paste_image(&self, doc: &DocRef, node: Option<String>, at: Option<(f64, f64)>) {
        let at = at.unwrap_or_else(|| doc.borrow().canvas.pointer());
        let sel = doc.borrow().canvas.selected();
        let into = node.or_else(|| (sel.len() == 1).then(|| sel[0].clone())).and_then(|id| Some((self.upload_slot(doc, &id)?, id)));
        let (me, doc, clip) = (self.clone(), doc.clone(), self.root.clipboard());
        glib::spawn_future_local(async move {
            let pics = match read_clipboard(&clip).await {
                Ok(p) if !p.is_empty() => p,
                Ok(_) => return me.append_log("[paste] no picture on the clipboard"),
                Err(e) => return me.append_log(&format!("[paste] {e}")),
            };
            let many = pics.len() > 1;
            for (i, (name, bytes)) in pics.into_iter().enumerate() {
                match &into {
                    // One node takes one picture; the rest get nodes of their own.
                    Some((idx, id)) if i == 0 => me.load_into_node(&doc, id.clone(), *idx, name, bytes),
                    _ => {
                        let k = if many { i as f64 * 40.0 } else { 0.0 };
                        me.place_image_at(&doc, name, bytes, (at.0 + k, at.1 + k));
                    }
                }
            }
        });
    }
}

/// Pictures on the clipboard as (file name, bytes): copied files, or image data.
async fn read_clipboard(clip: &gdk::Clipboard) -> Result<Vec<(String, Vec<u8>)>, String> {
    let f = clip.formats();
    if f.contains_type(gdk::FileList::static_type()) || f.contain_mime_type("text/uri-list") {
        if let Ok(v) = clip.read_value_future(gdk::FileList::static_type(), glib::Priority::DEFAULT).await {
            let files: Vec<PathBuf> = v.get::<gdk::FileList>().map(|l| l.files().iter().filter_map(|f| f.path()).collect()).unwrap_or_default();
            let got = gio::spawn_blocking(move || {
                files
                    .into_iter()
                    .filter(|p| p.extension().is_some_and(|e| ["png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff", "avif"].contains(&e.to_string_lossy().to_lowercase().as_str())))
                    .filter_map(|p| Some((p.file_name()?.to_string_lossy().into_owned(), std::fs::read(&p).ok()?)))
                    .collect::<Vec<_>>()
            })
            .await
            .unwrap_or_default();
            if !got.is_empty() {
                return Ok(got);
            }
        }
    }
    // Unique names: the upload overwrites, and an earlier paste may still be in use.
    let stamp = glib::DateTime::now_local().ok().and_then(|d| d.format("%Y%m%d-%H%M%S-%f").ok()).map_or_else(|| "image".into(), |s| s.to_string());
    let mimes: Vec<&str> = PASTE_MIMES.into_iter().filter(|m| f.contain_mime_type(m)).collect();
    if !mimes.is_empty() {
        if let Ok((stream, mime)) = clip.read_future(&mimes, glib::Priority::DEFAULT).await {
            let out = gio::MemoryOutputStream::new_resizable();
            let flags = gio::OutputStreamSpliceFlags::CLOSE_SOURCE | gio::OutputStreamSpliceFlags::CLOSE_TARGET;
            if out.splice_future(&stream, flags, glib::Priority::DEFAULT).await.is_ok() {
                let b = out.steal_as_bytes().to_vec();
                if !b.is_empty() {
                    let ext = mime.trim_start_matches("image/").replace("jpeg", "jpg");
                    return Ok(vec![(format!("pasted-{stamp}.{ext}"), b)]);
                }
            }
        }
    }
    let t = clip.read_texture_future().await.map_err(|e| e.to_string())?.ok_or("no picture on the clipboard")?;
    let b = gio::spawn_blocking(move || t.save_to_png_bytes().to_vec()).await.map_err(|_| "encoder panicked")?;
    Ok(vec![(format!("pasted-{stamp}.png"), b)])
}

/// Drop fetched drag copies older than a day.
fn prune_drags(dir: Option<&Path>) {
    let Some(rd) = dir.and_then(|d| std::fs::read_dir(d).ok()) else { return };
    for e in rd.flatten() {
        let old = e.metadata().and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|t| t.as_secs() > 86_400);
        if old {
            std::fs::remove_dir_all(e.path()).ok();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ghost_is_small_and_keeps_the_aspect() {
        assert_eq!(fit_in(3840.0, 1920.0, 96.0), (96.0, 48.0));
        assert_eq!(fit_in(40.0, 20.0, 96.0), (40.0, 20.0), "never enlarged");
        assert_eq!(fit_in(10_000.0, 2.0, 96.0).1, 1.0);
    }

    #[test]
    fn local_files_stay_inside_the_comfy_folder() {
        let root = std::env::temp_dir().join(format!("cg-pics-{}", std::process::id()));
        std::fs::create_dir_all(root.join("output/a b")).unwrap();
        std::fs::write(root.join("output/a b/x (1).png"), b"x").unwrap();
        std::fs::write(root.join("secret"), b"x").unwrap();
        assert_eq!(local_file(&root, "filename=x%20%281%29.png&subfolder=a%20b&type=output"), Some(root.join("output/a b/x (1).png")));
        assert_eq!(local_file(&root, "filename=x%20%281%29.png&subfolder=&type=output"), None);
        assert_eq!(local_file(&root, "filename=secret&subfolder=..&type=output"), None);
        assert_eq!(local_file(&root, "filename=..%2Fsecret&subfolder=&type=output"), None);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn copies_ask_for_the_original() {
        assert_eq!(full_query("filename=a.png&preview=webp;90&type=input"), "filename=a.png&type=input");
    }
}
