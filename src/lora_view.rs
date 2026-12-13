//! LoRA Manager (comfyui-lora-manager) is a web app its backend serves at `/loras`; there is
//! no native equivalent. Native ComfyUI hands it to a browser, which a Flatpak sandbox cannot
//! see (and which the user asked us not to do), so it runs in a WebKit view of our own — the
//! same WebKitGTK build the implant already links.

use adw::prelude::*;
use adw::glib;
use webkit::prelude::*;

thread_local! {
    /// One window, reused: the page holds the manager's SPA state (filters, scroll).
    static VIEW: std::cell::RefCell<Option<adw::Window>> = const { std::cell::RefCell::new(None) };
}

pub fn open(parent: Option<&gtk::Window>, url: &str) {
    VIEW.with(|slot| {
        if let Some(w) = slot.borrow().as_ref() {
            w.present();
            return;
        }
        let win = adw::Window::builder().title("LoRA Manager").default_width(1400).default_height(900).build();
        if let Some(p) = parent {
            win.set_transient_for(Some(p));
        }
        let head = adw::HeaderBar::new();
        let view = webkit::WebView::builder().build();
        // Matches the implant: software rendering, this machine's GL stack stalls WebKit.
        if let Some(s) = webkit::prelude::WebViewExt::settings(&view) {
            s.set_hardware_acceleration_policy(webkit::HardwareAccelerationPolicy::Never);
        }
        install_drop(&view);
        let tv = adw::ToolbarView::builder().content(&view).build();
        tv.add_top_bar(&head);
        win.set_content(Some(&tv));
        view.load_uri(url);
        let w = win.clone();
        win.connect_close_request(move |_| {
            VIEW.with(|s| s.borrow_mut().take());
            w.destroy();
            glib::Propagation::Proceed
        });
        win.present();
        slot.replace(Some(win));
    });
}

/// Page helpers for [`install_drop`]: find the card under a point, mirror its `drag-over`
/// highlight, and replay a drop on it with a real `File` so the manager's own card handler
/// (`ModelCard.js`: image/* or video/mp4 → replace-preview upload) does the rest.
const DROP_JS: &str = r#"
window.__cgCard = (x, y) => { const e = document.elementFromPoint(x, y); return e && e.closest('.model-card[data-filepath]'); };
window.__cgHover = (x, y) => {
  const c = x < 0 ? null : __cgCard(x, y);
  document.querySelectorAll('.model-card.drag-over').forEach(e => { if (e !== c) e.classList.remove('drag-over'); });
  if (c) c.classList.add('drag-over');
};
window.__cgDrop = async (x, y, name, src) => {
  __cgHover(-1, -1);
  const c = __cgCard(x, y);
  if (!c) return;
  const b = await (await fetch(src)).blob();
  const dt = new DataTransfer();
  dt.items.add(new File([b], name, { type: b.type }));
  c.dispatchEvent(new DragEvent('drop', { dataTransfer: dt, bubbles: true, cancelable: true }));
};
"#;

/// Drop an image on a LoRA card to make it the preview, like the manager in a browser. WebKit's
/// own drop only sees real files, and our in-app drags (queue, media browser) carry a JSON
/// string instead, so the view takes every drop natively and hands the card a `File`.
fn install_drop(view: &webkit::WebView) {
    if let Some(ucm) = view.user_content_manager() {
        ucm.add_script(&webkit::UserScript::new(DROP_JS, webkit::UserContentInjectedFrames::TopFrame, webkit::UserScriptInjectionTime::Start, &[], &[]));
    }
    let drop = gtk::DropTarget::new(glib::Type::INVALID, gtk::gdk::DragAction::COPY);
    drop.set_types(&[gtk::gdk::FileList::static_type(), String::static_type()]);
    // Capture: ahead of WebKit's own target on the same widget.
    drop.set_propagation_phase(gtk::PropagationPhase::Capture);
    let run = |v: &webkit::WebView, js: String| v.evaluate_javascript(&js, None, None, gtk::gio::Cancellable::NONE, |_| {});
    let css = |v: &webkit::WebView, x: f64, y: f64| (x / v.zoom_level(), y / v.zoom_level());
    let v = view.clone();
    drop.connect_motion(move |_, x, y| {
        let (x, y) = css(&v, x, y);
        run(&v, format!("__cgHover({x},{y})"));
        gtk::gdk::DragAction::COPY
    });
    let v = view.clone();
    drop.connect_leave(move |_| run(&v, "__cgHover(-1,-1)".into()));
    let v = view.clone();
    drop.connect_drop(move |_, val, x, y| {
        let (x, y) = css(&v, x, y);
        let Some((name, src)) = source(val) else { return false };
        let call = move |v: &webkit::WebView, src: String| {
            let args = serde_json::to_string(&(&name, src)).unwrap_or_default();
            run(v, format!("__cgDrop({x},{y},...{args})"));
        };
        match src {
            Src::Url(u) => call(&v, u),
            Src::File(p) => {
                let v = v.clone();
                glib::spawn_future_local(async move {
                    let p2 = p.clone();
                    let Ok(Ok(bytes)) = gtk::gio::spawn_blocking(move || std::fs::read(p2)).await else { return };
                    let mime = gtk::gio::content_type_guess(Some(&p), Some(&bytes[..])).0;
                    let mime = gtk::gio::content_type_get_mime_type(&mime).map_or("application/octet-stream".into(), |m| m.to_string());
                    call(&v, format!("data:{mime};base64,{}", glib::base64_encode(&bytes)));
                });
            }
        }
        true
    });
    view.add_controller(drop);
}

enum Src {
    File(std::path::PathBuf),
    Url(String),
}

/// (file name, where to read it) from a file-manager drop, a URI string, or an in-app picture.
fn source(v: &glib::Value) -> Option<(String, Src)> {
    let name = |p: &std::path::Path| p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if let Ok(l) = v.get::<gtk::gdk::FileList>() {
        let p = l.files().first()?.path()?;
        return Some((name(&p), Src::File(p)));
    }
    let s = v.get::<String>().ok()?;
    if let Some(d) = crate::workspace::parse_image_drag(&s) {
        // Queue pictures live on the server (same origin as this page); browser files on disk.
        return match (d.paths.into_iter().next(), d.query) {
            (Some(p), _) => Some((name(&p), Src::File(p))),
            (None, Some(q)) => Some((d.name, Src::Url(format!("/view?{q}")))),
            _ => None,
        };
    }
    let u = s.lines().next()?.trim();
    if u.starts_with("file://") {
        let p = gtk::gio::File::for_uri(u).path()?;
        return Some((name(&p), Src::File(p)));
    }
    u.starts_with("http").then(|| (u.rsplit('/').next().unwrap_or("image").to_owned(), Src::Url(u.to_owned())))
}
