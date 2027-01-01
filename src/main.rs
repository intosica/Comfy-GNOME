// SPDX-License-Identifier: GPL-3.0-only
// Comfy-GNOME — native GTK4/Libadwaita frontend for ComfyUI.
// Canvas design adapted from Helvum (c) Tom A. Wagner, GPL-3.0-only.

mod api;
mod backend;
mod dasiwa;
mod erenodes;
mod graph_view;
mod imgtools;
mod implant;
mod lora_view;
mod maskedit;
mod model_preview;
mod nodesearch;
#[cfg(test)]
mod perf;
mod pngmeta;
mod prompt;
mod registry;
mod settings_defs;
mod workflow;
mod canvas;
mod splash;
mod theme;
mod workspace;

use adw::prelude::*;

pub const APP_ID: &str = "io.github.comfygnome.ComfyGnome";

fn gtk_weak_upgrade(w: &adw::gtk::glib::WeakRef<adw::ApplicationWindow>) -> Option<adw::ApplicationWindow> {
    w.upgrade()
}

fn main() -> adw::glib::ExitCode {
    // Bundled Adwaita symbolic icons. GTK picks up <resource-base-path>/icons
    // (derived from APP_ID) automatically, so they work under any icon theme.
    adw::gio::resources_register_include!("comfy-gnome.gresource").expect("register resources");
    // One UI per session: a second instance would share (and then tear down) the first one's
    // backend, and a backend must never outlive the UI that owns it. The lock is also what the
    // backend guard watches, so it has to be claimed before anything can be launched.
    // For agents/scripts: relaunch the running UI's backend without closing the UI.
    // Same as `gapplication action io.github.comfygnome.ComfyGnome restart-backend`.
    // `--queue PATH…`: open each workflow (JSON or PNG with metadata) in the running UI and queue it there.
    let argv: Vec<String> = std::env::args().collect();
    let queue: Vec<String> = argv.iter().skip_while(|a| *a != "--queue").skip(1).cloned().collect();
    if argv.iter().any(|a| a == "--restart-backend") || argv.iter().any(|a| a == "--queue") {
        use adw::glib::{prelude::ToVariant, Variant};
        let none = adw::gio::Cancellable::NONE;
        let calls: Vec<(&str, Vec<Variant>)> = if queue.is_empty() {
            vec![("restart-backend", vec![])]
        } else {
            queue.iter().map(|p| {
                let abs = std::fs::canonicalize(p).map(|a| a.to_string_lossy().into_owned()).unwrap_or_else(|_| p.clone());
                ("queue-file", vec![abs.to_variant()])
            }).collect()
        };
        let bus = match adw::gio::bus_get_sync(adw::gio::BusType::Session, none) {
            Ok(b) => b,
            Err(e) => {
                eprintln!("comfy-gnome: no session bus ({e})");
                return adw::glib::ExitCode::FAILURE;
            }
        };
        for (name, param) in calls {
            let args = (name, param, std::collections::HashMap::<String, Variant>::new()).to_variant();
            let r = bus.call_sync(Some(APP_ID), "/io/github/comfygnome/ComfyGnome", "org.freedesktop.Application", "ActivateAction", Some(&args), None, adw::gio::DBusCallFlags::NONE, 5000, none);
            if let Err(e) = r {
                eprintln!("comfy-gnome: no running instance ({e})");
                return adw::glib::ExitCode::FAILURE;
            }
        }
        return adw::glib::ExitCode::SUCCESS;
    }
    let auto = match parse_cli() {
        Ok(a) => a,
        Err(e) => {
            eprintln!("comfy-gnome: {e}\n{CLI_HELP}");
            return adw::glib::ExitCode::FAILURE;
        }
    };
    AUTO.with(|a| *a.borrow_mut() = auto);
    if !backend::claim_ui() {
        eprintln!("comfy-gnome: another instance is already running");
        return adw::glib::ExitCode::SUCCESS;
    }
    let app = adw::Application::builder().application_id(APP_ID).build();
    // glibc gave every worker thread its own 64 MB arena and kept freed image buffers: ~6 GB
    // swapped after a day (12-25). Few arenas + a periodic trim hands memory back.
    unsafe { libc::mallopt(libc::M_ARENA_MAX, 2) };
    adw::glib::timeout_add_seconds_local(60, || {
        unsafe { libc::malloc_trim(0) };
        adw::glib::ControlFlow::Continue
    });
    watch_stalls();
    app.connect_startup(|_| match_system_look());
    app.connect_activate(build_window);
    // Our flags are parsed above; GApplication would reject them as unknown options.
    app.run_with_args(&std::env::args().take(1).collect::<Vec<_>>())
}

/// `CG_STALL_DEBUG=<ms>`: report on stderr whenever the UI thread was busy for longer than that.
fn watch_stalls() {
    let Some(limit) = std::env::var("CG_STALL_DEBUG").ok().and_then(|v| v.parse::<u128>().ok()) else { return };
    let last = std::cell::Cell::new(std::time::Instant::now());
    adw::glib::timeout_add_local_full(std::time::Duration::from_millis(5), adw::glib::Priority::HIGH, move || {
        let gap = last.replace(std::time::Instant::now()).elapsed().as_millis();
        if gap > limit {
            let t = adw::glib::DateTime::now_local().ok().and_then(|d| d.format("%H:%M:%S.%f").ok()).unwrap_or_default();
            eprintln!("[stall] {t} UI thread busy for {gap} ms");
        }
        adw::glib::ControlFlow::Continue
    });
}

const CLI_HELP: &str = "\
Usage: comfy-gnome [OPTION…]
Without options the splash screen asks what to do. For agents and scripts:
  --launch              start the backend with the splash's saved settings (same as \"Launch ComfyUI\")
  --connect             skip the splash, connect to an already-running backend (same as \"Skip\")
  --script PATH         launch script to run (implies --launch)
  --comfy-dir PATH      ComfyUI folder to run main.py from (implies --launch)
  --args \"ARGS\"         extra backend arguments, shell-quoted (with --launch)
  --host HOST           backend host (default 127.0.0.1)
  --port N              backend port (default 8188)
  --restart-backend     relaunch the running UI's backend, keep the UI
  --queue PATH…         open each workflow (.json, or .png with embedded workflow) in the running UI
                        as a temporary tab and queue it once from there (live previews, outputs, history)
Overrides apply to this run only; the splash's saved settings are not changed.";

/// What the command line asked for: `None` = show the splash.
#[derive(Default)]
struct Auto {
    launch: bool,
    connect: bool,
    script: Option<std::path::PathBuf>,
    comfy_dir: Option<std::path::PathBuf>,
    args: Option<String>,
    host: Option<String>,
    port: Option<u16>,
}

fn parse_cli() -> Result<Option<Auto>, String> {
    let mut a = Auto::default();
    let mut it = std::env::args().skip(1);
    let mut any = false;
    while let Some(k) = it.next() {
        let (k, inline) = match k.split_once('=') {
            Some((k, v)) if k.starts_with("--") => (k.to_owned(), Some(v.to_owned())),
            _ => (k, None),
        };
        let mut val = || inline.clone().or_else(|| it.next()).ok_or(format!("{k} needs a value"));
        match k.as_str() {
            "-h" | "--help" => {
                println!("{CLI_HELP}");
                std::process::exit(0);
            }
            "--launch" => a.launch = true,
            "--connect" | "--skip" => a.connect = true,
            "--script" => a.script = Some(val()?.into()),
            "--comfy-dir" => a.comfy_dir = Some(val()?.into()),
            "--args" => a.args = Some(val()?),
            "--host" => a.host = Some(val()?),
            "--port" => a.port = Some(val()?.parse().map_err(|_| "--port needs a number".to_string())?),
            _ => return Err(format!("unknown option {k}")),
        }
        any = true;
    }
    if a.launch && a.connect {
        return Err("--launch and --connect exclude each other".into());
    }
    if a.script.is_some() || a.comfy_dir.is_some() {
        a.launch = !a.connect;
    }
    if any && !a.launch && !a.connect {
        a.connect = true; // only --host/--port given: connect there
    }
    Ok(any.then_some(a))
}

/// Saved splash settings with the command line's overrides; `None` when the splash should show.
fn cli_config() -> Option<backend::LaunchConfig> {
    let a = AUTO.with(|a| a.borrow_mut().take())?;
    let mut c = backend::LaunchConfig::load();
    if let Some(d) = a.comfy_dir {
        c.comfy_dir = Some(d);
        c.script = None; // an explicit folder wins over the saved script…
    }
    if let Some(s) = a.script {
        c.script = Some(s); // …unless a script is given too (it always has priority)
    }
    if let Some(v) = a.args {
        c.args = v;
    }
    if let Some(v) = a.host {
        c.host = v;
    }
    if let Some(v) = a.port {
        c.port = v;
    }
    if a.connect {
        c.script = None;
        c.comfy_dir = None;
        c.args.clear();
    } else if c.script.is_none() && c.comfy_dir.is_none() {
        eprintln!("comfy-gnome: --launch: no launch script or ComfyUI folder saved; pass --script or --comfy-dir");
    }
    Some(c)
}

/// The Flatpak runtime ships a newer libadwaita (other palette) and has no host fonts, so the same
/// binary looked different there. Pin the 1.5 palette the native build uses, and the font the
/// host's generic "Sans" resolves to.
fn match_system_look() {
    use adw::gtk;
    if adw::minor_version() > 5 {
        let provider = gtk::CssProvider::new();
        if let Some(d) = gtk::gdk::Display::default() {
            gtk::style_context_add_provider_for_display(&d, &provider, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
        let apply = move |sm: &adw::StyleManager| {
            provider.load_from_string(if sm.is_dark() { include_str!("../data/adw-1.5-dark.css") } else { include_str!("../data/adw-1.5-light.css") })
        };
        let sm = adw::StyleManager::default();
        apply(&sm);
        sm.connect_dark_notify(apply);
    }
    if backend::in_flatpak() {
        // GNOME 50's default UI font differs from the host's; use the one the native build gets.
        if let Some(s) = gtk::Settings::default() {
            let size = s.gtk_font_name().and_then(|f| f.rsplit_once(' ').map(|(_, n)| n.to_owned())).unwrap_or_else(|| "9".into());
            s.set_gtk_font_name(Some(&format!("Noto Sans {size}")));
        }
    }
}

thread_local! {
    /// The workspace window and workspace. Dialogs (Settings, Templates) are registered with the
    /// application too, so a second launch used to present whichever of them had focus last —
    /// which reads as "the app only opens Settings". Activation now always raises the workspace.
    static MAIN: std::cell::RefCell<Option<adw::gtk::glib::WeakRef<adw::ApplicationWindow>>> = const { std::cell::RefCell::new(None) };
    static WS: std::cell::RefCell<Option<workspace::Workspace>> = const { std::cell::RefCell::new(None) };
    static AUTO: std::cell::RefCell<Option<Auto>> = const { std::cell::RefCell::new(None) };
}

fn build_window(app: &adw::Application) {
    if let Some(win) = MAIN.with(|m| m.borrow().as_ref().and_then(gtk_weak_upgrade)) {
        if let Some(ws) = WS.with(|w| w.borrow().clone()) {
            ws.hide_dialogs();
        }
        win.present();
        return;
    }
    let stack = adw::gtk::Stack::builder()
        .transition_type(adw::gtk::StackTransitionType::Crossfade)
        .build();
    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title("Comfy-GNOME")
        .default_width(1280)
        .default_height(800)
        .content(&adw::gtk::Overlay::builder().child(&stack).build())
        .build();

    let ws = workspace::Workspace::new();
    WS.with(|w| *w.borrow_mut() = Some(ws.clone()));
    stack.add_named(&ws.root, Some("workspace"));
    {
        let ws = ws.clone();
        let app = app.clone();
        // Not connect_destroy: it never fires when the app quits via the last window closing.
        window.connect_close_request(move |_| {
            ws.stop_backend();
            // The hidden Settings/Templates windows are still registered with the app and keep
            // it alive after the main window is gone (zombie process holding the D-Bus name).
            app.quit();
            adw::glib::Propagation::Proceed
        });
    }
    {
        // Files dropped anywhere on the window (not just over a canvas): the canvas targets
        // are children, so this one only sees drops that missed them.
        let ws = ws.clone();
        let drop = adw::gtk::DropTarget::new(adw::glib::Type::INVALID, adw::gtk::gdk::DragAction::COPY);
        drop.set_types(&[adw::gtk::gdk::FileList::static_type(), adw::gtk::gdk::Texture::static_type(), String::static_type()]);
        drop.connect_drop(move |_, v, _, _| {
            if workspace::pictures::local().is_some() {
                return false; // our own picture let go beside the canvas: nothing to do
            }
            let Ok(list) = v.get::<adw::gtk::gdk::FileList>() else {
                let (ws, v) = (ws.clone(), v.clone());
                workspace::tabmenu::defer(move || { ws.drop_value(&v, (0.0, 0.0)); });
                return true;
            };
            let (ws, files) = (ws.clone(), list.files());
            workspace::tabmenu::defer(move || files.iter().for_each(|f| ws.drop_file(f)));
            true
        });
        window.add_controller(drop);
    }
    {
        // `kill`/`pkill`/logout deliver SIGTERM/SIGHUP/SIGINT: GTK ignores them by default, so
        // the app died without stop() and the backend was orphaned (see backend::spawn).
        for sig in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            let (ws, app) = (ws.clone(), app.clone());
            adw::glib::unix_signal_add_local(sig, move || {
                ws.stop_backend();
                app.quit();
                adw::glib::ControlFlow::Break
            });
        }
    }
    {
        // Safety net for the other exit paths (Ctrl+Q from the app menu, D-Bus quit,
        // a crash in another window): never leave a spawned ComfyUI behind.
        let ws = ws.clone();
        app.connect_shutdown(move |_| ws.stop_backend());
    }

    {
        let ws = ws.clone();
        let act = adw::gio::SimpleAction::new("restart-backend", None);
        act.connect_activate(move |_, _| ws.reboot_now());
        app.add_action(&act);
    }

    {
        let ws = ws.clone();
        let act = adw::gio::SimpleAction::new("queue-file", Some(adw::glib::VariantTy::STRING));
        act.connect_activate(move |_, p| {
            if let Some(path) = p.and_then(|v| v.str()) {
                ws.queue_file(path);
            }
        });
        app.add_action(&act);
    }

    if let Some(cfg) = cli_config() {
        // --launch / --connect: straight to the workspace, as if the splash button was pressed.
        stack.set_visible_child_name("workspace");
        ws.start(cfg);
    } else {
        let stack_c = stack.clone();
        let splash = splash::build(&window, move |cfg| {
            stack_c.set_visible_child_name("workspace");
            ws.start(cfg);
        });
        stack.add_named(&splash, Some("splash"));
        stack.set_visible_child_name("splash");
    }
    MAIN.with(|m| *m.borrow_mut() = Some(window.downgrade()));
    window.present();
}
