// SPDX-License-Identifier: GPL-3.0-only
//! Settings dialog, laid out like the web UI's.
//!
//! `/api/settings` only stores values; names, categories, types and options come from the
//! frontend/extension JS (`crate::settings_defs`). Both are fetched off the main thread, so
//! the window opens at once on the User page and the APPLICATION SETTINGS list fills in
//! when the scan finishes. Edits are optimistic: the local value changes, then
//! `POST /api/settings/{key}` runs in a worker and the footer reports the outcome.

use super::Workspace;
use crate::settings_defs::{self, category_label, plain, Catalog, SettingDef};
use adw::prelude::*;
use serde_json::Value;
use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

const ACCOUNT_URL: &str = "https://platform.comfy.org";

thread_local! {
    /// The single live Settings window (weak: it clears when the window is destroyed).
    static OPEN: RefCell<Option<gtk::glib::WeakRef<adw::Window>>> = const { RefCell::new(None) };
}

#[derive(Clone, PartialEq)]
enum Page {
    User,
    Cat(String),
    /// Our own settings (Comfy-GNOME section), listed right after "Comfy".
    Gnome,
    Keybinding,
    Extension,
    About,
}

struct Dlg {
    win: adw::Window,
    nav: gtk::ListBox,
    body: gtk::Box,
    status: gtk::Label,
    search: gtk::SearchEntry,
    /// Backing store: edited here first, so the next render shows the new value.
    values: RefCell<BTreeMap<String, Value>>,
    /// Definitions merged with the stored keys; None while loading.
    cat: RefCell<Option<Rc<Catalog>>>,
    /// Workspace, so a snap setting takes effect without a reconnect.
    ws: Workspace,
    /// One entry per nav row; `None` for captions.
    pages: RefCell<Vec<Option<Page>>>,
    current: RefCell<Page>,
    nodes: usize,
}

/// Close the settings window if it is open; `true` when there was one (gear toggles).
pub(super) fn close_open() -> bool {
    // Hide, don't destroy: the window is a singleton, and a destroyed window cannot be
    // presented again (it stays reachable through the signal handlers' `Dlg`).
    match OPEN.with(|o| o.borrow().as_ref().and_then(|w| w.upgrade())) {
        Some(win) if win.is_visible() => {
            win.set_visible(false);
            true
        }
        _ => false,
    }
}

pub(super) fn open(ws: &Workspace) {
    // One window only: a second Ctrl+, or gear click raises the open one.
    if let Some(win) = OPEN.with(|o| o.borrow().as_ref().and_then(|w| w.upgrade())) {
        win.present();
        return;
    }
    install_css();

    let win = adw::Window::builder().title("Settings").default_width(1040).default_height(780).build();
    // A toplevel the GtkApplication does not own never gets pointer input on X11.
    if let Some(root) = ws.tabs.root().and_downcast::<gtk::Window>() {
        win.set_transient_for(Some(&root));
        if let Some(app) = root.application().and_downcast::<gtk::Application>() {
            app.add_window(&win);
        }
    }

    {
        let w = win.clone();
        win.connect_close_request(move |_| {
            w.set_visible(false);
            gtk::glib::Propagation::Stop
        });
    }

    // Escape / Ctrl+W always get you out, whatever the window manager does with the
    // title bar (on a plain X session there may not be a close button at all).
    {
        let keys = gtk::EventControllerKey::new();
        // Capture: the focused search entry would otherwise eat Escape (clear the query).
        keys.set_propagation_phase(gtk::PropagationPhase::Capture);
        let w = win.clone();
        keys.connect_key_pressed(move |_, key, _, mods| {
            let esc = key == gtk::gdk::Key::Escape;
            let ctrl_w = key == gtk::gdk::Key::w && mods.contains(gtk::gdk::ModifierType::CONTROL_MASK);
            if esc || ctrl_w {
                w.set_visible(false);
                gtk::glib::Propagation::Stop
            } else {
                gtk::glib::Propagation::Proceed
            }
        });
        win.add_controller(keys);
    }

    // Sidebar: "⚙ Settings", search, navigation list.
    let side_title = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    side_title.append(&gtk::Image::from_icon_name("cg-emblem-system-symbolic"));
    side_title.append(&gtk::Label::builder().label("Settings").css_classes(["heading"]).build());
    let side_hb = adw::HeaderBar::builder().title_widget(&side_title).show_end_title_buttons(false).build();
    let search = gtk::SearchEntry::builder().placeholder_text("Search Settings...").margin_top(6).margin_bottom(6).margin_start(10).margin_end(10).build();
    let nav = gtk::ListBox::builder().selection_mode(gtk::SelectionMode::Single).css_classes(["navigation-sidebar"]).build();
    let nav_scroller = gtk::ScrolledWindow::builder().child(&nav).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();
    let side_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    side_box.append(&search);
    side_box.append(&nav_scroller);
    let side = adw::ToolbarView::builder().content(&side_box).width_request(260).css_classes(["cg-settings-sidebar"]).build();
    side.add_top_bar(&side_hb);

    // Content: clamped page + footer status.
    let body = gtk::Box::new(gtk::Orientation::Vertical, 12);
    body.set_margin_top(12);
    body.set_margin_bottom(24);
    body.set_margin_start(24);
    body.set_margin_end(24);
    let clamp = adw::Clamp::builder().maximum_size(720).tightening_threshold(560).child(&body).build();
    let scroller = gtk::ScrolledWindow::builder().child(&clamp).hexpand(true).vexpand(true).hscrollbar_policy(gtk::PolicyType::Never).build();
    let status = gtk::Label::builder().xalign(0.0).css_classes(["dim-label", "caption"]).margin_start(24).margin_end(24).margin_top(6).margin_bottom(6).build();
    let pane = gtk::Box::new(gtk::Orientation::Vertical, 0);
    pane.append(&scroller);
    pane.append(&status);
    let content = adw::ToolbarView::builder().content(&pane).hexpand(true).build();
    content.add_top_bar(&adw::HeaderBar::builder().show_title(false).build());

    let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    root.append(&side);
    root.append(&gtk::Separator::new(gtk::Orientation::Vertical));
    root.append(&content);
    win.set_content(Some(&root));

    let dlg = Rc::new(Dlg {
        win: win.clone(),
        nav: nav.clone(),
        body,
        status,
        search: search.clone(),
        values: RefCell::new(BTreeMap::new()),
        cat: RefCell::new(None),
        ws: ws.clone(),
        pages: RefCell::new(Vec::new()),
        current: RefCell::new(Page::User),
        nodes: ws.registry.borrow().len(),
    });

    fill_nav(&dlg);
    let d = dlg.clone();
    nav.connect_row_selected(move |_, row| {
        let Some(row) = row else { return };
        let page = d.pages.borrow().get(row.index() as usize).cloned().flatten();
        let Some(page) = page else { return };
        *d.current.borrow_mut() = page.clone();
        if !d.search.text().is_empty() {
            d.search.set_text("");
        }
        show(&d, &page);
    });
    let d = dlg.clone();
    search.connect_search_changed(move |e| {
        let q = e.text().trim().to_lowercase();
        if q.is_empty() {
            let cur = d.current.borrow().clone();
            show(&d, &cur);
        } else {
            matches(&d, &q);
        }
    });
    select(&dlg, &Page::User);
    win.present();
    OPEN.with(|o| *o.borrow_mut() = Some(win.downgrade()));

    // Definitions (cached after the first scan) + current values, off the main thread.
    // Opened before the backend connects: wait for it. The window is a singleton that is
    // hidden, not destroyed, so this must fill *this* dialog even while it is hidden;
    // reopening later just presents it again.
    let (ws, weak) = (ws.clone(), win.downgrade());
    gtk::glib::spawn_future_local(async move {
        let c = loop {
            if let Some(c) = ws.client.borrow().clone() {
                break c;
            }
            dlg.status.set_text("Not connected to a backend yet; settings load when it answers.");
            gtk::glib::timeout_future(std::time::Duration::from_secs(1)).await;
            if weak.upgrade().is_none() {
                return;
            }
        };
        dlg.status.set_text("Loading settings…");
        let res = gtk::gio::spawn_blocking(move || {
            let cat = settings_defs::catalog(&c);
            let values = c.settings();
            let merged = settings_defs::merge(&cat, values.as_ref().unwrap_or(&BTreeMap::new()));
            (merged, values)
        })
        .await;
        // A worker panic used to leave "Loading…" up forever; show the stored keys instead.
        let (mut merged, values) = res.unwrap_or_else(|_| (settings_defs::merge(&Catalog::default(), &BTreeMap::new()), Err("settings scan failed".into())));
        // Live definitions from the extensions themselves (computed options, onChange).
        if let Some(r) = crate::implant::ready().await {
            merged = settings_defs::overlay(&merged, &r.settings, &r.core_options);
        }
        match values {
            Ok(v) => {
                dlg.values.replace(v);
                dlg.status.set_text("");
            }
            Err(e) => {
                dlg.status.set_text(&format!("Could not read settings: {e}"));
            }
        }
        dlg.cat.replace(Some(Rc::new(merged)));
        fill_nav(&dlg);
        let cur = dlg.current.borrow().clone();
        select(&dlg, &cur);
    });
}

fn install_css() {
    thread_local!(static DONE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
    if DONE.with(|d| d.replace(true)) {
        return;
    }
    let css = gtk::CssProvider::new();
    css.load_from_string(".cg-settings-sidebar { background-color: @sidebar_bg_color; color: @sidebar_fg_color; }");
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(&display, &css, gtk::STYLE_PROVIDER_PRIORITY_APPLICATION);
    }
}

fn cat_icon(c: &str) -> &'static str {
    match c {
        "Comfy" => "cg-emblem-system-symbolic",
        "LiteGraph" => "cg-network-wired-symbolic",
        "Appearance" => "cg-applications-graphics-symbolic",
        "Mask Editor" => "cg-document-edit-symbolic",
        "3D" => "cg-package-x-generic-symbolic",
        _ => "cg-application-x-addon-symbolic",
    }
}

fn fill_nav(d: &Rc<Dlg>) {
    d.nav.remove_all();
    d.pages.borrow_mut().clear();
    caption(d, "ACCOUNT");
    item(d, "User", "cg-avatar-default-symbolic", Page::User);
    caption(d, "APPLICATION SETTINGS");
    let cat = d.cat.borrow().clone();
    match cat {
        Some(cat) => {
            for c in &cat.categories {
                item(d, category_label(c), cat_icon(c), Page::Cat(c.clone()));
                if c == "Comfy" {
                    item(d, "Comfy-GNOME", "cg-comfy-gnome-symbolic", Page::Gnome);
                }
            }
            if !cat.categories.iter().any(|c| c == "Comfy") {
                item(d, "Comfy-GNOME", "cg-comfy-gnome-symbolic", Page::Gnome);
            }
        }
        None => {
            let row = gtk::ListBoxRow::builder().activatable(false).selectable(false).build();
            let bx = gtk::Box::new(gtk::Orientation::Horizontal, 10);
            bx.set_margin_start(12);
            bx.set_margin_top(6);
            bx.set_margin_bottom(6);
            bx.append(&gtk::Spinner::builder().spinning(true).build());
            bx.append(&gtk::Label::builder().label("Loading…").css_classes(["dim-label"]).build());
            row.set_child(Some(&bx));
            d.pages.borrow_mut().push(None);
            d.nav.append(&row);
        }
    }
    caption(d, "SPECIAL SETTINGS");
    item(d, "Keybinding", "cg-input-keyboard-symbolic", Page::Keybinding);
    item(d, "Extension", "cg-application-x-addon-symbolic", Page::Extension);
    item(d, "About", "cg-help-about-symbolic", Page::About);
}

fn select(d: &Rc<Dlg>, page: &Page) {
    let i = d.pages.borrow().iter().position(|p| p.as_ref() == Some(page));
    match i.and_then(|i| d.nav.row_at_index(i as i32)) {
        // The row-selected handler renders it (and it re-renders if it was already selected).
        Some(row) => {
            d.nav.unselect_all();
            d.nav.select_row(Some(&row));
        }
        None => show(d, page),
    }
}

fn caption(d: &Rc<Dlg>, text: &str) {
    let row = gtk::ListBoxRow::builder().activatable(false).selectable(false).build();
    let l = gtk::Label::builder().label(text).xalign(0.0).css_classes(["dim-label", "caption-heading"]).margin_top(14).margin_bottom(4).margin_start(8).build();
    row.set_child(Some(&l));
    d.pages.borrow_mut().push(None);
    d.nav.append(&row);
}

fn item(d: &Rc<Dlg>, label: &str, icon: &str, page: Page) {
    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    bx.set_margin_top(4);
    bx.set_margin_bottom(4);
    bx.set_margin_start(4);
    bx.append(&gtk::Image::from_icon_name(icon));
    bx.append(&gtk::Label::builder().label(label).xalign(0.0).hexpand(true).ellipsize(gtk::pango::EllipsizeMode::End).build());
    let row = gtk::ListBoxRow::builder().child(&bx).build();
    d.pages.borrow_mut().push(Some(page));
    d.nav.append(&row);
}

fn clear(bx: &gtk::Box) {
    while let Some(c) = bx.first_child() {
        bx.remove(&c);
    }
}

fn combo_row(d: &Rc<Dlg>, g: &adw::PreferencesGroup, key: &'static str, title: &str, sub: &str, opts: &[&str], vals: &'static [&'static str]) -> adw::ComboRow {
    let cur = d.values.borrow().get(key).and_then(Value::as_str).map(|c| if c == "one" { "step" } else { c }).and_then(|c| vals.iter().position(|v| *v == c)).unwrap_or(0);
    let r = adw::ComboRow::builder().title(title).subtitle(sub).model(&gtk::StringList::new(opts)).selected(cur as u32).build();
    let dd = d.clone();
    r.connect_selected_notify(move |c| commit(&dd, key, Value::from(vals[c.selected() as usize])));
    g.add(&r);
    r
}

fn title(d: &Rc<Dlg>, text: &str) {
    d.body.append(&gtk::Label::builder().label(text).xalign(0.0).css_classes(["title-2"]).margin_top(12).build());
    d.body.append(&gtk::Separator::new(gtk::Orientation::Horizontal));
}

fn note(d: &Rc<Dlg>, text: &str) {
    d.body.append(&gtk::Label::builder().label(text).xalign(0.0).wrap(true).css_classes(["dim-label"]).build());
}

/// A section: optional heading + a boxed list to put rows in.
fn group(d: &Rc<Dlg>, heading: &str) -> adw::PreferencesGroup {
    if !heading.is_empty() {
        d.body.append(&gtk::Label::builder().label(heading).xalign(0.0).css_classes(["heading"]).margin_top(8).build());
    }
    let g = adw::PreferencesGroup::new();
    d.body.append(&g);
    g
}

fn show(d: &Rc<Dlg>, page: &Page) {
    clear(&d.body);
    let cat = d.cat.borrow().clone();
    match page {
        Page::User => user(d),
        Page::Keybinding => keybindings(d),
        Page::About => about(d),
        Page::Gnome => {
            title(d, "Comfy-GNOME");
            let g = group(d, "Editing");
            text_editor_row(d, &g);
            caption_row(d, &g);
            let g = group(d, "Tag suggestions");
            combo_row(d, &g, SUGGEST_ENTER, "Enter key", "While suggested tags are showing in a text box. A double-tap does the other one: break the line, or accept", &["Accept tag", "New line"], &["accept", "break"]);
            let tap = adw::SpinRow::with_range(100.0, 1000.0, 50.0);
            tap.set_title("Double-tap time");
            tap.set_subtitle(&format!("Longest pause between the two Enter presses, in milliseconds (default {})", crate::canvas::widgets::DOUBLE_TAP_MS));
            tap.set_value(d.values.borrow().get(SUGGEST_TAP).and_then(Value::as_f64).unwrap_or(f64::from(crate::canvas::widgets::DOUBLE_TAP_MS)));
            let dd = d.clone();
            tap.connect_value_notify(move |r| commit(&dd, SUGGEST_TAP, Value::from(r.value())));
            g.add(&tap);
            let g = group(d, "Canvas");
            let rows: [(&str, &str, &str, &[&str], &[&str]); 10] = [
                (IMAGE_DRAG, "Dragging a picture in a node", "Drag it out to another node, the file manager or any other app; or move the node with it (the title bar always moves the node)", &["Drags the picture", "Moves the node"], &["out", "move"]),
                (SLOT_HOVER, "Socket hover", "Input/output dot under the pointer (widget inputs like find1/replace1 too): grow like ComfyUI, glow, outline ring, or nothing", &["Expand", "Glow", "Outline", "Off"], &["expand", "glow", "outline", "off"]),
                (LINK_BTN, "Link render button", "Next to the Log/Preview toggle. Menu: pick a link style. Toggle: just hide/show links like ComfyUI", &["Link style menu", "Hide/show only", "Hidden"], &["menu", "toggle", "hidden"]),
                (LINK_SHOW, "Show link button", "Keep it visible, or only while the Log/Preview dock is collapsed", &["Always", "Only when dock collapsed"], &["always", "collapsed"]),
                (RESIZE_SIDE, "Resize corner side", "Node and group resize grips; the link slot stays on its side", &["Right", "Left"], &["right", "left"]),
                (RESIZE_GRIP, "Resize corner size", "The triangle at a node's bottom corner: shrinks and grows with zoom like ComfyUI, or stays one size on screen", &["Follows zoom", "Static"], &["zoom", "fixed"]),
                (LORA_ROWS, "LoRA Manager rows", "Lora Loader (LoraManager): the extension's own editor in the node, or our simpler canvas list", &["Extension's editor", "Canvas list"], &["page", "canvas"]),
                (SIZE_COPY, "Copy / paste node size", "Node menu: Copy Size, then Paste Size on the same kind of node or any node that can be resized to match", &["Show", "Hide"], &["on", "off"]),
                (FIND_IN_TEXT, "Ctrl+F while editing a prompt", "Opening Find from inside the in-place prompt editor either finishes the edit, or keeps the editor open beside the find bar (Esc there returns to the prompt)", &["Finish editing", "Keep editor open"], &["finish", "keep"]),
                (SHIFT_IND, "Shift indicator", "Extra cue while Shift is held: a \u{201c}Shift\u{201d} badge at the bottom right, underlined tab titles, or both. Run still turns into Queue Prompt (Front) and unsaved dots hide, like ComfyUI", &["Badge", "Underline tabs", "Both", "Off"], &["badge", "underline", "both", "off"]),
            ];
            for (key, title, sub, opts, vals) in rows {
                combo_row(d, &g, key, title, sub, opts, vals);
            }
            let g = group(d, "Queue & batch");
            let step = combo_row(d, &g, BATCH_STEP, "Batch count arrows", "The +/- beside Run: double/halve like ComfyUI (1, 2, 4, 8…), step by a number you pick, or odd numbers (1, 3, 5, 7…)", &["Double / halve", "Step by…", "Odd"], &["double", "step", "odd"]);
            let by = adw::SpinRow::with_range(1.0, 99.0, 1.0);
            by.set_title("Step by");
            by.set_subtitle("How far each arrow press moves the batch count");
            by.set_value(d.values.borrow().get(BATCH_N).and_then(Value::as_f64).unwrap_or(1.0));
            by.set_visible(step.selected() == 1);
            let dd = d.clone();
            by.connect_value_notify(move |r| commit(&dd, BATCH_N, Value::from(r.value())));
            let by2 = by.clone();
            step.connect_selected_notify(move |c| by2.set_visible(c.selected() == 1));
            g.add(&by);
            let on = d.values.borrow().get(BATCH_BTN).and_then(Value::as_str) == Some("on");
            let r = adw::SwitchRow::builder().title("Batch mode button").subtitle("A small button between the batch count and Save that switches the arrow behaviour from the top bar").active(on).build();
            let dd = d.clone();
            r.connect_active_notify(move |r| commit(&dd, BATCH_BTN, Value::from(if r.is_active() { "on" } else { "off" })));
            g.add(&r);
            combo_row(d, &g, QUEUE_TABS, "Queue tab order", "Which filter tab comes first in the Queue sidebar", &["All, Completed", "Completed, All"], &["all", "done"]);
            combo_row(d, &g, QUEUE_ORDER, "Queue order", "Running and pending jobs: first-queued on top (chronological), or newest on top with the running job nearest the finished list", &["Oldest first", "Newest first"], &["oldest", "newest"]);
            combo_row(d, &g, QUEUE_COUNT, "Queued counter", "Number of pending jobs, joined to the Clear queue button", &["Left of Clear queue", "Right of Clear queue", "Hidden"], &["before", "after", "off"]);
            combo_row(d, &g, QUEUE_RELOAD, "Reload button", "Where the queue reload button sits: in line with Clear queue (which then stops short of the tabs\u{2019} edge), or at the sidebar edge so Clear queue spans the full tab width", &["Right of Clear queue", "Left of Clear queue", "Sidebar edge"], &["right", "left", "edge"]);
            let g = group(d, "Sidebar");
            side_theme_row(d, &g);
            let r = adw::SwitchRow::builder()
                .title("Pin sidebar toggle")
                .subtitle("Keep the toggle in the top-left corner instead of moving with the sidebar")
                .active(d.ws.pin_toggle_on())
                .build();
            let dd = d.clone();
            r.connect_active_notify(move |r| commit(&dd, PIN_TOGGLE, Value::Bool(r.is_active())));
            g.add(&r);
            let always = d.values.borrow().get(TOGGLE_CIRCLE).and_then(Value::as_str) == Some("always");
            let r = adw::ComboRow::builder()
                .title("Pinned toggle background")
                .subtitle("The circle behind the pinned sidebar toggle")
                .model(&gtk::StringList::new(&["Only while the sidebar is open", "Always"]))
                .selected(always as u32)
                .build();
            let dd = d.clone();
            r.connect_selected_notify(move |c| commit(&dd, TOGGLE_CIRCLE, Value::from(if c.selected() == 1 { "always" } else { "active" })));
            g.add(&r);
        }
        Page::Extension => match cat {
            Some(cat) => extensions(d, &cat),
            None => loading(d, "Extension"),
        },
        Page::Cat(c) => {
            title(d, category_label(c));
            if c == "Appearance" {
                palette_row(d);
                gnome_appearance(d);
            }
            let Some(cat) = cat else { return loading(d, "") };
            let defs: Vec<&SettingDef> = cat.defs.iter().filter(|s| s.category() == c && !skip(&s.id)).collect();
            let mut sections: Vec<&str> = Vec::new();
            for s in &defs {
                if !sections.contains(&s.section()) {
                    sections.push(s.section());
                }
            }
            for sec in sections {
                let g = group(d, sec);
                for s in defs.iter().filter(|s| s.section() == sec) {
                    g.add(&setting_row(d, s));
                }
            }
        }
    }
}

fn loading(d: &Rc<Dlg>, name: &str) {
    if !name.is_empty() {
        title(d, name);
    }
    let bx = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    bx.append(&gtk::Spinner::builder().spinning(true).build());
    bx.append(&gtk::Label::builder().label("Loading setting definitions from the backend…").css_classes(["dim-label"]).build());
    d.body.append(&bx);
}

fn matches(d: &Rc<Dlg>, q: &str) {
    clear(&d.body);
    title(d, "Matches");
    let Some(cat) = d.cat.borrow().clone() else { return loading(d, "") };
    let hit = |s: &SettingDef| [&s.name, &s.id, &s.tooltip].iter().any(|t| t.to_lowercase().contains(q));
    let hits: Vec<&SettingDef> = cat.defs.iter().filter(|s| hit(s) && !skip(&s.id)).take(200).collect();
    note(d, &format!("{} setting(s) for “{q}”", hits.len()));
    for c in &cat.categories {
        let in_cat: Vec<&&SettingDef> = hits.iter().filter(|s| s.category() == c).collect();
        if in_cat.is_empty() {
            continue;
        }
        let g = group(d, category_label(c));
        for s in in_cat {
            g.add(&setting_row(d, s));
        }
    }
}

fn value_of(d: &Rc<Dlg>, s: &SettingDef) -> Value {
    d.values.borrow().get(&s.id).cloned().unwrap_or_else(|| s.default.clone())
}

fn setting_row(d: &Rc<Dlg>, s: &SettingDef) -> gtk::Widget {
    let v = value_of(d, s);
    let sub = s.tooltip.trim();
    let key = s.id.clone();
    match s.kind.as_str() {
        "boolean" if !v.is_array() && !v.is_object() => {
            let r = adw::SwitchRow::builder().title(&s.name).subtitle(sub).use_markup(false).active(v.as_bool().unwrap_or(false)).tooltip_text(&key).build();
            let d = d.clone();
            r.connect_active_notify(move |r| commit(&d, &key, Value::Bool(r.is_active())));
            r.upcast()
        }
        "number" | "slider" if v.is_number() || v.is_null() => {
            let int = s.step.map_or(v.is_i64() || v.is_u64() || v.is_null(), |st| st.fract() == 0.0);
            let step = s.step.unwrap_or(if int { 1.0 } else { 0.01 });
            let r = adw::SpinRow::with_range(s.min.unwrap_or(-1e9), s.max.unwrap_or(1e9), step);
            r.set_title(&s.name);
            r.set_subtitle(sub);
            r.set_use_markup(false);
            r.set_tooltip_text(Some(&key));
            r.set_digits(if int { 0 } else { (-step.log10()).ceil().clamp(1.0, 4.0) as u32 });
            r.set_value(v.as_f64().unwrap_or(0.0));
            let d = d.clone();
            r.connect_value_notify(move |r| {
                let v = if int { Value::from(r.value().round() as i64) } else { Value::from(r.value()) };
                if d.values.borrow().get(&key) != Some(&v) {
                    commit(&d, &key, v);
                }
            });
            r.upcast()
        }
        "combo" if !s.options.is_empty() => {
            let mut labels: Vec<String> = s.options.iter().map(|(l, _)| l.clone()).collect();
            let mut values: Vec<Value> = s.options.iter().map(|(_, v)| v.clone()).collect();
            // Keep a stored value the definition doesn't list, so the row doesn't lie.
            let at = values.iter().position(|o| *o == v || plain(o) == plain(&v)).unwrap_or_else(|| {
                labels.push(plain(&v));
                values.push(v.clone());
                values.len() - 1
            });
            let model = gtk::StringList::new(&labels.iter().map(String::as_str).collect::<Vec<_>>());
            let r = adw::ComboRow::builder().title(&s.name).subtitle(sub).use_markup(false).model(&model).selected(at as u32).tooltip_text(&key).build();
            let d = d.clone();
            r.connect_selected_notify(move |r| {
                if let Some(v) = values.get(r.selected() as usize) {
                    commit(&d, &key, v.clone());
                }
            });
            r.upcast()
        }
        "text" | "string" | "url" | "color" | "combo" | "number" | "slider" if !v.is_array() && !v.is_object() => {
            let r = adw::ActionRow::builder().title(&s.name).subtitle(sub).use_markup(false).tooltip_text(&key).build();
            let e = gtk::Entry::builder().text(plain(&v).trim_matches('"')).width_chars(22).valign(gtk::Align::Center).build();
            if v.is_null() {
                e.set_text("");
            }
            let numeric = v.is_number();
            let save = {
                let d = d.clone();
                move |e: &gtk::Entry| {
                    let t = e.text().to_string();
                    let v = if numeric { t.parse::<f64>().map(Value::from).unwrap_or(Value::String(t)) } else { Value::String(t) };
                    if d.values.borrow().get(&key) != Some(&v) {
                        commit(&d, &key, v);
                    }
                }
            };
            let s2 = save.clone();
            e.connect_activate(move |e| s2(e));
            let focus = gtk::EventControllerFocus::new();
            let e2 = e.clone();
            focus.connect_leave(move |_| save(&e2));
            e.add_controller(focus);
            r.add_suffix(&e);
            r.upcast()
        }
        _ => {
            // Custom widgets (a JS function), images, lists/objects: show, don't pretend to edit.
            let r = adw::ActionRow::builder().title(&s.name).subtitle(sub).use_markup(false).tooltip_text(&key).build();
            let text = if s.kind == "custom" && v.is_null() { "Configured in the web UI".to_owned() } else { plain(&v) };
            r.add_suffix(&gtk::Label::builder().label(text).ellipsize(gtk::pango::EllipsizeMode::End).max_width_chars(32).css_classes(["dim-label"]).build());
            r.upcast()
        }
    }
}

fn commit(d: &Rc<Dlg>, key: &str, v: Value) {
    d.values.borrow_mut().insert(key.to_owned(), v.clone());
    if key == "Comfy.LinkRenderMode" {
        let mode = v.as_i64().unwrap_or(2) as i32;
        d.ws.set_link_mode(mode);
    }
    if key == PALETTE || key == INVERT_TEXT || key == COLOR_HUNT {
        let vals = d.values.borrow().clone();
        apply_theme(|k| vals.get(k).cloned());
        d.ws.redraw_canvases();
    }
    apply_gnome(key, &v);
    if matches!(key, BATCH_STEP | BATCH_N | BATCH_BTN | QUEUE_TABS | QUEUE_ORDER | QUEUE_COUNT | QUEUE_RELOAD) {
        d.ws.apply_queue_ui();
    }
    if key == RESIZE_SIDE || key == RESIZE_GRIP || key == SLOT_HOVER {
        d.ws.redraw_canvases();
    }
    if key == LORA_ROWS {
        d.ws.refresh_rows();
    }
    if key == CAPTION {
        set_caption_above(v.as_str() == Some("above"));
    }
    if key == PIN_TOGGLE {
        (d.ws.pin_toggle)(v.as_bool().unwrap_or(false));
    }
    if key == SIDE_THEME {
        d.ws.set_side_themed(v.as_bool().unwrap_or(false));
    }
    if key == TEXT_EDITOR {
        crate::canvas::widgets::set_inline_text(v.as_str() == Some("inline"));
    }
    if key == "D2.ProgressPreview.Visible" {
        d.ws.d2.set_enabled(v.as_bool().unwrap_or(true));
    }
    if key == "Comfy.Minimap.Visible" {
        super::set_minimap(v.as_bool().unwrap_or(true));
        d.ws.redraw_canvases();
    }
    if key == "Comfy.Execution.PreviewMethod" {
        d.ws.set_preview_method(v.as_str().unwrap_or("default"));
    }
    if key == "Comfy.SnapToGrid.GridSize" || key == "pysssss.SnapToGrid" {
        let values = d.values.borrow();
        let grid = values.get("Comfy.SnapToGrid.GridSize").and_then(Value::as_f64).unwrap_or(0.0);
        let always = values.get("pysssss.SnapToGrid").and_then(Value::as_bool).unwrap_or(false);
        drop(values);
        d.ws.set_snap(always, grid);
    }
    crate::implant::apply_setting(key, &v);
    let Some(c) = d.ws.client.borrow().clone() else { return };
    let (k, status) = (key.to_owned(), d.status.clone());
    let key = k.clone();
    gtk::glib::spawn_future_local(async move {
        match gtk::gio::spawn_blocking(move || c.set_setting(&k, v)).await {
            Ok(Ok(())) => status.set_text(&format!("Saved {key}")),
            Ok(Err(e)) => status.set_text(&format!("Could not save {key}: {e}")),
            Err(_) => {}
        }
    });
}

fn user(d: &Rc<Dlg>) {
    title(d, "My Account Settings");
    d.body.append(&gtk::Label::builder().label("Log in to your account").xalign(0.0).margin_top(6).build());
    let btn = gtk::Button::builder().child(&adw::ButtonContent::builder().icon_name("cg-avatar-default-symbolic").label("Sign In / Sign Up").build()).css_classes(["suggested-action"]).halign(gtk::Align::Start).build();
    let (win, status) = (d.win.clone(), d.status.clone());
    btn.connect_clicked(move |_| {
        let status = status.clone();
        gtk::UriLauncher::new(ACCOUNT_URL).launch(Some(&win), gtk::gio::Cancellable::NONE, move |r| {
            if let Err(e) = r {
                status.set_text(&format!("Could not open {ACCOUNT_URL}: {e}"));
            }
        });
    });
    d.body.append(&btn);
    note(d, "Sign-in happens in your browser at platform.comfy.org. Comfy-GNOME talks to your local backend and keeps no account session.");
}

fn keybindings(d: &Rc<Dlg>) {
    title(d, "Keybinding");
    note(d, "This app's shortcuts are fixed; the web UI's Comfy.Keybinding settings don't apply here.");
    let sections: [(&str, &[(&str, &str)]); 3] = [
        ("Queue", &[("Ctrl+Enter", "Run"), ("Ctrl+Shift+Enter", "Run at front of queue (Shift+Run button too)"), ("Ctrl+Alt+Enter", "Interrupt")]),
        (
            "Canvas",
            &[
                (".", "Fit view"),
                ("Esc", "Leave subgraph"),
                ("Alt+C", "Collapse selected nodes"),
                ("Ctrl+B", "Bypass selected nodes"),
                ("Ctrl+M", "Mute selected nodes"),
                ("Ctrl+G", "Group selected nodes"),
                ("Shift+Click", "Add to selection"),
                ("Alt+Drag on a wire", "Add a reroute (drag a reroute to move it, Shift+Drag to branch a new wire)"),
            ],
        ),
        (
            "Workflow & windows",
            &[("Ctrl+S", "Save"), ("Ctrl+,", "Settings"), ("Shift+Close tab", "Close without the unsaved-changes prompt"), ("← → PgUp PgDn", "Image lightbox: step through a job's images"), ("Esc", "Image lightbox: close")],
        ),
    ];
    for (sec, keys) in sections {
        let g = group(d, sec);
        for (k, what) in keys {
            let r = adw::ActionRow::builder().title(*what).use_markup(false).build();
            r.add_suffix(&gtk::Label::builder().label(*k).css_classes(["monospace", "dim-label"]).build());
            g.add(&r);
        }
    }
}

fn extensions(d: &Rc<Dlg>, cat: &Catalog) {
    const KEY: &str = "Comfy.Extension.Disabled";
    title(d, "Extension");
    note(d, "Disabled extensions are stored in Comfy.Extension.Disabled. The web UI applies changes after a reload; this app doesn't run extension JS.");
    let mut packs: Vec<&str> = Vec::new();
    for (p, _) in &cat.extensions {
        if !packs.contains(&p.as_str()) {
            packs.push(p);
        }
    }
    for p in packs {
        let g = group(d, p);
        for (_, name) in cat.extensions.iter().filter(|(x, _)| x == p) {
            let off = d.values.borrow().get(KEY).and_then(Value::as_array).is_some_and(|a| a.iter().any(|v| v.as_str() == Some(name)));
            let r = adw::SwitchRow::builder().title(name).use_markup(false).active(!off).build();
            let (d, name) = (d.clone(), name.clone());
            r.connect_active_notify(move |r| {
                let mut list: Vec<Value> = d.values.borrow().get(KEY).and_then(Value::as_array).cloned().unwrap_or_default();
                list.retain(|v| v.as_str() != Some(&name));
                if !r.is_active() {
                    list.push(Value::String(name.clone()));
                }
                commit(&d, KEY, Value::Array(list));
            });
            g.add(&r);
        }
    }
}

/// Settings the web UI also has, which we render ourselves (as a real picker).
const OURS: [&str; 2] = ["Comfy.ColorPalette", "Comfy.CustomColorPalettes"];
/// Settings that make no sense without the web UI's DOM node renderer: the canvas is drawn
/// natively, so "Nodes 2.0" would be a switch that changes nothing here.
const HIDDEN: [&str; 1] = ["Comfy.VueNodes.Enabled"];
fn skip(id: &str) -> bool {
    OURS.contains(&id) || HIDDEN.contains(&id)
}
/// The web UI's own key: the chosen palette's id (`dark`, `light`, `nord`, a file stem in the themes folder, …).
pub const PALETTE: &str = "Comfy.ColorPalette";
/// Server settings: `true` inverts every text colour; a Color Hunt code (24 hex digits, "" = off) replaces the palette.
pub const INVERT_TEXT: &str = "ComfyGNOME.InvertText";
pub const COLOR_HUNT: &str = "ComfyGNOME.ColorHunt";

/// Palette + Comfy-GNOME overrides from the stored settings (startup and live edits); callers redraw.
pub fn apply_theme(get: impl Fn(&str) -> Option<Value>) {
    crate::theme::set_overrides(get(INVERT_TEXT).and_then(|v| v.as_bool()).unwrap_or(false), get(COLOR_HUNT).as_ref().and_then(Value::as_str).unwrap_or(""));
    crate::theme::set(get(PALETTE).as_ref().and_then(Value::as_str).unwrap_or("dark"));
}

/// Server setting (so every client shares it): `"inline"` or `"legacy"` (the default pop-up).
pub const TEXT_EDITOR: &str = "ComfyGNOME.TextEditor";
/// Server setting: where the image preview's "name - 1/3" line sits, `"below"` (default) or `"above"`.
pub const CAPTION: &str = "ComfyGNOME.PreviewCaption";

/// Server setting: `true` paints the left sidebar in the palette's menu colours.
pub const PIN_TOGGLE: &str = "ComfyGNOME.PinSidebarToggle";
pub const SIDE_THEME: &str = "ComfyGNOME.SidebarTheme";
/// `active`|`always`: when the pinned sidebar toggle shows its circle.
pub const TOGGLE_CIRCLE: &str = "ComfyGNOME.SidebarToggleCircle";
thread_local! {
    static CIRCLE_ALWAYS: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static CORNER: std::cell::RefCell<Option<gtk::ToggleButton>> = const { std::cell::RefCell::new(None) };
}
/// The pinned corner toggle: its circle follows `TOGGLE_CIRCLE` and the sidebar state.
pub fn register_corner(b: &gtk::ToggleButton) {
    CORNER.with(|c| *c.borrow_mut() = Some(b.clone()));
    b.connect_active_notify(|_| corner_refresh());
    corner_refresh();
}
fn corner_refresh() {
    CORNER.with(|c| {
        if let Some(b) = &*c.borrow() {
            let on = CIRCLE_ALWAYS.with(std::cell::Cell::get) || b.is_active();
            for (cls, want) in [("osd", on), ("flat", !on)] {
                if want {
                    b.add_css_class(cls);
                } else {
                    b.remove_css_class(cls);
                }
            }
        }
    });
}

/// Link-render button beside the dock toggle: behaviour (`menu`|`toggle`|`hidden`) and
/// visibility (`always`|`collapsed` = only while the dock is collapsed).
pub const LINK_BTN: &str = "ComfyGNOME.LinkButton";
pub const LINK_SHOW: &str = "ComfyGNOME.LinkButtonShow";
/// `left`|`right`: side of the node/group resize corner (and the grip).
pub const RESIZE_SIDE: &str = "ComfyGNOME.ResizeSide";
/// `expand`|`glow`|`outline`|`off`: look of the socket dot under the pointer.
pub const SLOT_HOVER: &str = "ComfyGNOME.SlotHover";
/// `zoom`|`fixed`: resize corner follows canvas zoom, or keeps a fixed screen size.
pub const RESIZE_GRIP: &str = "ComfyGNOME.ResizeGrip";
/// `double`|`step`|`odd` (old `one` = step by 1): what the batch-count arrows do.
pub const BATCH_STEP: &str = "ComfyGNOME.BatchStep";
pub const BATCH_N: &str = "ComfyGNOME.BatchStepBy";
/// `on`|`off`: the top-bar button that switches the batch mode.
pub const BATCH_BTN: &str = "ComfyGNOME.BatchButton";
/// `all`|`done`: first Queue-sidebar tab. `oldest`|`newest`: live job order. `before`|`after`|`off`: queue counter button.
pub const QUEUE_TABS: &str = "ComfyGNOME.QueueTabs";
pub const QUEUE_ORDER: &str = "ComfyGNOME.QueueOrder";
pub const QUEUE_COUNT: &str = "ComfyGNOME.QueueCount";
/// `right`|`left`: reload beside the Clear queue pair; `edge`: at the sidebar edge.
pub const QUEUE_RELOAD: &str = "ComfyGNOME.QueueReload";
thread_local! {
    static BATCH: std::cell::RefCell<(String, f64)> = std::cell::RefCell::new(("double".into(), 1.0));
    static QUEUE_CFG: std::cell::RefCell<[String; 4]> = std::cell::RefCell::new(["all".into(), "oldest".into(), "before".into(), "right".into()]);
}
pub fn batch_mode() -> (String, f64) {
    BATCH.with(|b| b.borrow().clone())
}
thread_local!(static BATCH_ON: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
pub fn batch_button() -> bool {
    BATCH_ON.with(std::cell::Cell::get)
}
pub fn queue_cfg() -> [String; 4] {
    QUEUE_CFG.with(|c| c.borrow().clone())
}
/// Next batch count after an arrow press (`up`), per `BATCH_STEP`; the caller clamps.
pub fn batch_step(cur: f64, up: bool) -> f64 {
    let (mode, n) = batch_mode();
    match (mode.as_str(), up) {
        ("step", true) => cur + n,
        ("step", false) => cur - n,
        ("odd", true) => cur + if cur % 2.0 == 0.0 { 1.0 } else { 2.0 },
        ("odd", false) => cur - if cur % 2.0 == 0.0 { 1.0 } else { 2.0 },
        (_, true) => cur * 2.0,
        (_, false) => (cur / 2.0).floor(),
    }
}
/// `indicator`|`underline`|`both`|`off`: what holding Shift shows (see `tabmenu::setup_shift_indicator`).
/// `finish`|`keep`: Ctrl+F inside the in-place prompt editor finishes the edit or keeps it open.
/// What Enter does with tag suggestions up: "accept" (double-tap = new line) or "break" (swapped).
pub const SUGGEST_ENTER: &str = "ComfyGNOME.SuggestEnter";
/// Double-tap time in ms; unset = `widgets::DOUBLE_TAP_MS`.
pub const SUGGEST_TAP: &str = "ComfyGNOME.SuggestDoubleTap";
/// Dragging the picture inside a canvas node: "out" (to other nodes and apps) or "move" the node.
pub const IMAGE_DRAG: &str = "ComfyGNOME.NodeImageDrag";
pub const FIND_IN_TEXT: &str = "ComfyGNOME.FindInText";
pub const SHIFT_IND: &str = "ComfyGNOME.ShiftIndicator";
thread_local!(static SHIFT_MODE: std::cell::Cell<(bool, bool)> = const { std::cell::Cell::new((true, false)) });
/// (\u{201c}Shift\u{201d} badge, underlined tab titles)
pub fn shift_indicator() -> (bool, bool) {
    SHIFT_MODE.with(std::cell::Cell::get)
}
pub const LORA_ROWS: &str = "ComfyGNOME.LoraRows";
/// `on`|`off`: node menu "Copy Size" / "Paste Size".
pub const SIZE_COPY: &str = "ComfyGNOME.NodeSizeCopy";
thread_local!(static SIZE_COPY_ON: std::cell::Cell<bool> = const { std::cell::Cell::new(true) });
pub fn size_copy() -> bool {
    SIZE_COPY_ON.with(std::cell::Cell::get)
}

thread_local! {
    static LINK_CFG: std::cell::RefCell<(String, String)> = std::cell::RefCell::new(("menu".into(), "always".into()));
    static LINK_W: std::cell::RefCell<Option<(gtk::Button, gtk::ToggleButton)>> = const { std::cell::RefCell::new(None) };
}
pub fn link_behaviour() -> String {
    LINK_CFG.with(|c| c.borrow().0.clone())
}
pub fn register_link_button(b: &gtk::Button, collapse: &gtk::ToggleButton) {
    LINK_W.with(|w| *w.borrow_mut() = Some((b.clone(), collapse.clone())));
    link_refresh();
}
pub fn link_refresh() {
    let (mode, show) = LINK_CFG.with(|c| c.borrow().clone());
    LINK_W.with(|w| {
        if let Some((b, col)) = &*w.borrow() {
            b.set_visible(mode != "hidden" && (show == "always" || col.is_active()));
        }
    });
}
/// Apply a Comfy-GNOME setting that changes widgets/canvas behaviour (startup + live edits).
pub fn apply_gnome(key: &str, v: &Value) {
    let s = v.as_str().unwrap_or("");
    match key {
        LINK_BTN => LINK_CFG.with(|c| c.borrow_mut().0 = if s.is_empty() { "menu".into() } else { s.into() }),
        LINK_SHOW => LINK_CFG.with(|c| c.borrow_mut().1 = if s.is_empty() { "always".into() } else { s.into() }),
        RESIZE_SIDE => crate::canvas::set_resize_left(s == "left"),
        BATCH_STEP => BATCH.with(|b| {
            let mut b = b.borrow_mut();
            // pre-0.2.0-beta.19 "one" = step by 1
            if s == "one" { b.1 = 1.0 }
            b.0 = match s { "one" => "step", "step" | "odd" => s, _ => "double" }.into();
        }),
        BATCH_N => BATCH.with(|b| b.borrow_mut().1 = v.as_f64().unwrap_or(1.0).clamp(1.0, 99.0)),
        BATCH_BTN | QUEUE_TABS | QUEUE_ORDER | QUEUE_COUNT | QUEUE_RELOAD => {
            let i = [QUEUE_TABS, QUEUE_ORDER, QUEUE_COUNT, QUEUE_RELOAD].iter().position(|k| *k == key);
            if let Some(i) = i {
                QUEUE_CFG.with(|c| c.borrow_mut()[i] = if s.is_empty() { ["all", "oldest", "before", "right"][i].into() } else { s.into() });
            } else {
                BATCH_ON.with(|c| c.set(s == "on"));
            }
        }
        SLOT_HOVER => crate::canvas::set_hover_fx(s),
        RESIZE_GRIP => crate::canvas::set_grip_fixed(s == "fixed"),
        LORA_ROWS => crate::graph_view::set_lm_page(s != "canvas"),
        SIZE_COPY => SIZE_COPY_ON.with(|c| c.set(s != "off")),
        SUGGEST_ENTER => crate::canvas::widgets::set_suggest_enter(s == "break"),
        SUGGEST_TAP => crate::canvas::widgets::set_double_tap(v.as_f64().unwrap_or(0.0) as u32),
        IMAGE_DRAG => crate::canvas::set_image_drag(s != "move"),
        FIND_IN_TEXT => crate::canvas::widgets::set_find_keeps_editor(s == "keep"),
        TOGGLE_CIRCLE => {
            CIRCLE_ALWAYS.with(|c| c.set(s == "always"));
            corner_refresh();
        }
        SHIFT_IND => SHIFT_MODE.with(|c| c.set((matches!(s, "" | "badge" | "indicator" | "both"), matches!(s, "underline" | "both")))),
        _ => return,
    }
    link_refresh();
}

thread_local!(static CAPTION_ABOVE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) });
pub fn set_caption_above(on: bool) {
    CAPTION_ABOVE.with(|c| c.set(on));
}
pub fn caption_above() -> bool {
    CAPTION_ABOVE.with(std::cell::Cell::get)
}

fn palette_row(d: &Rc<Dlg>) {
    let g = group(d, "");
    let pals = crate::theme::list();
    let cur = d.values.borrow().get(PALETTE).and_then(Value::as_str).unwrap_or("dark").to_owned();
    let names: Vec<&str> = pals.iter().map(|(_, n)| n.as_str()).collect();
    let r = adw::ComboRow::builder()
        .title("Color Palette")
        .subtitle("Built in, plus any palette JSON in the themes folder")
        .model(&gtk::StringList::new(&names))
        .selected(pals.iter().position(|(i, _)| *i == cur).unwrap_or(0) as u32)
        .build();
    r.add_prefix(&gtk::Image::from_icon_name("cg-applications-graphics-symbolic"));
    let ids: Vec<String> = pals.into_iter().map(|(i, _)| i).collect();
    let dd = d.clone();
    r.connect_selected_notify(move |c| {
        if let Some(id) = ids.get(c.selected() as usize) {
            commit(&dd, PALETTE, Value::from(id.as_str()));
        }
    });
    // Import: copy a ComfyUI-format palette JSON into the themes folder and re-render.
    let imp = gtk::Button::builder().icon_name("cg-document-open-symbolic").valign(gtk::Align::Center).tooltip_text("Import a palette (.json)").css_classes(["flat"]).build();
    let dd = d.clone();
    imp.connect_clicked(move |_| {
        let dd = dd.clone();
        gtk::FileDialog::new().open(Some(&dd.win.clone()), gtk::gio::Cancellable::NONE, move |res| {
            let Some(f) = res.ok().and_then(|f| f.path()) else { return };
            let ok = std::fs::read_to_string(&f).ok().and_then(|j| crate::theme::parse(&j)).is_some();
            let dest = crate::theme::user_dir().join(f.file_name().unwrap_or_default());
            if ok && std::fs::create_dir_all(crate::theme::user_dir()).is_ok() && std::fs::copy(&f, dest).is_ok() {
                dd.status.set_text("Palette imported");
                let cur = dd.current.borrow().clone();
                show(&dd, &cur);
            } else {
                dd.status.set_text("Not a ComfyUI palette file (needs id, name, colors)");
            }
        });
    });
    r.add_suffix(&imp);
    g.add(&r);
}

/// Appearance → Comfy-GNOME: invert text, Color Hunt theme override.
fn gnome_appearance(d: &Rc<Dlg>) {
    let g = group(d, "Comfy-GNOME");
    let inv = d.values.borrow().get(INVERT_TEXT).and_then(Value::as_bool).unwrap_or(false);
    let r = adw::SwitchRow::builder().title("Invert text colours").subtitle("Every text colour flipped (canvas titles, widgets and the window), for palettes whose text is hard to read").active(inv).build();
    let dd = d.clone();
    r.connect_active_notify(move |r| commit(&dd, INVERT_TEXT, Value::Bool(r.is_active())));
    g.add(&r);

    let cur = d.values.borrow().get(COLOR_HUNT).and_then(Value::as_str).unwrap_or("").to_owned();
    let exp = adw::ExpanderRow::builder()
        .title("Color Hunt theme")
        .subtitle(if cur.is_empty() { "Off: the colour palette above is used" } else { "Overrides the colour palette above" })
        .build();
    exp.add_prefix(&gtk::Image::from_icon_name("cg-applications-graphics-symbolic"));
    if let Some(c) = crate::theme::hunt_colors(&cur) {
        exp.add_suffix(&swatch(&c, 56, 18));
    }
    g.add(&exp);
    let pick = |d: &Rc<Dlg>, code: String| {
        commit(d, COLOR_HUNT, Value::from(code));
        let cur = d.current.borrow().clone();
        show(d, &cur);
    };
    // Code or link: colorhunt.co/palette/<code>.
    let entry = adw::EntryRow::builder().title("Palette link or code from colorhunt.co").show_apply_button(true).build();
    let dd = d.clone();
    entry.connect_apply(move |e| {
        let t = e.text().to_lowercase();
        let code: String = t.trim().trim_end_matches('/').rsplit('/').next().unwrap_or("").chars().filter(|c| c.is_ascii_hexdigit()).collect();
        if crate::theme::hunt_colors(&code).is_some() {
            pick(&dd, code);
        } else {
            dd.status.set_text("Not a Color Hunt palette (24 hex digits, as in colorhunt.co/palette/…)");
        }
    });
    exp.add_row(&entry);
    let sort = adw::ComboRow::builder().title("Browse").model(&gtk::StringList::new(&["Popular", "New", "Random"])).build();
    exp.add_row(&sort);
    let flow = gtk::FlowBox::builder().selection_mode(gtk::SelectionMode::None).max_children_per_line(6).min_children_per_line(3).row_spacing(6).column_spacing(6).margin_top(8).margin_bottom(8).margin_start(8).margin_end(8).homogeneous(true).build();
    let holder = gtk::ListBoxRow::builder().activatable(false).child(&flow).build();
    exp.add_row(&holder);
    let off = gtk::Button::builder().label("Turn off").halign(gtk::Align::End).css_classes(["flat"]).sensitive(!cur.is_empty()).build();
    let dd = d.clone();
    off.connect_clicked(move |_| pick(&dd, String::new()));
    exp.add_row(&gtk::ListBoxRow::builder().activatable(false).child(&off).build());
    let load = {
        let (dd, flow) = (d.clone(), flow.clone());
        Rc::new(move |sort: &'static str| {
            while let Some(c) = flow.first_child() {
                flow.remove(&c);
            }
            flow.append(&gtk::Spinner::builder().spinning(true).build());
            let (dd, flow) = (dd.clone(), flow.clone());
            gtk::glib::spawn_future_local(async move {
                let got = gtk::gio::spawn_blocking(move || hunt_feed(sort)).await.ok().flatten();
                while let Some(c) = flow.first_child() {
                    flow.remove(&c);
                }
                let Some(codes) = got else {
                    flow.append(&gtk::Label::builder().label("Couldn't reach colorhunt.co").css_classes(["dim-label"]).build());
                    return;
                };
                for code in codes {
                    let Some(c) = crate::theme::hunt_colors(&code) else { continue };
                    let b = gtk::Button::builder().child(&swatch(&c, 96, 40)).tooltip_text(format!("colorhunt.co/palette/{code}")).css_classes(["flat", "hunt-swatch"]).build();
                    let dd = dd.clone();
                    b.connect_clicked(move |_| pick(&dd, code.clone()));
                    flow.append(&b);
                }
            });
        })
    };
    let first = Rc::new(std::cell::Cell::new(true));
    let l = load.clone();
    exp.connect_expanded_notify(move |e| {
        if e.is_expanded() && first.replace(false) {
            l("popular");
        }
    });
    sort.connect_selected_notify(move |c| load(["popular", "new", "random"][c.selected() as usize]));
}

/// Four-stripe preview of a Color Hunt palette.
fn swatch(c: &[u32; 4], w: i32, h: i32) -> gtk::DrawingArea {
    let c = *c;
    let a = gtk::DrawingArea::builder().content_width(w).content_height(h).valign(gtk::Align::Center).build();
    a.set_draw_func(move |_, cr, w, h| {
        let (w, h) = (w as f64, h as f64);
        let r = 6.0_f64.min(h / 2.0);
        cr.new_sub_path();
        cr.arc(w - r, r, r, -std::f64::consts::FRAC_PI_2, 0.0);
        cr.arc(w - r, h - r, r, 0.0, std::f64::consts::FRAC_PI_2);
        cr.arc(r, h - r, r, std::f64::consts::FRAC_PI_2, std::f64::consts::PI);
        cr.arc(r, r, r, std::f64::consts::PI, 1.5 * std::f64::consts::PI);
        cr.close_path();
        cr.clip();
        for (i, x) in c.iter().enumerate() {
            cr.set_source_rgb(((x >> 16) & 0xff) as f64 / 255.0, ((x >> 8) & 0xff) as f64 / 255.0, (x & 0xff) as f64 / 255.0);
            cr.rectangle(0.0, h * i as f64 / 4.0, w, h / 4.0 + 0.5);
            cr.fill().ok();
        }
    });
    a
}

/// Palette codes from colorhunt.co's own feed (what its front page loads): `sort` = popular|new|random.
fn hunt_feed(sort: &str) -> Option<Vec<String>> {
    let r = ureq::post("https://colorhunt.co/php/feed.php")
        .timeout(std::time::Duration::from_secs(15))
        .send_form(&[("step", "0"), ("sort", sort), ("tags", ""), ("timeframe", "4000")])
        .ok()?;
    let v: Value = r.into_json().ok()?;
    Some(v.as_array()?.iter().filter_map(|p| Some(p["code"].as_str()?.to_owned())).take(48).collect())
}

fn text_editor_row(d: &Rc<Dlg>, g: &adw::PreferencesGroup) {
    let model = gtk::StringList::new(&["Legacy (pop-up editor)", "Edit in place"]);
    let r = adw::ComboRow::builder()
        .title("Text Editor")
        .subtitle("Where multiline prompts are edited")
        .model(&model)
        .selected(crate::canvas::widgets::inline_text() as u32)
        .build();
    let d = d.clone();
    r.connect_selected_notify(move |c| commit(&d, TEXT_EDITOR, Value::from(if c.selected() == 1 { "inline" } else { "legacy" })));
    g.add(&r);
}

fn caption_row(d: &Rc<Dlg>, g: &adw::PreferencesGroup) {
    let r = adw::ComboRow::builder()
        .title("Image preview file name")
        .subtitle("Shown outside the picture, on the dimmed backdrop")
        .model(&gtk::StringList::new(&["Below the image", "Above the image"]))
        .selected(caption_above() as u32)
        .build();
    let d = d.clone();
    r.connect_selected_notify(move |c| commit(&d, CAPTION, Value::from(if c.selected() == 1 { "above" } else { "below" })));
    g.add(&r);
}

fn side_theme_row(d: &Rc<Dlg>, g: &adw::PreferencesGroup) {
    let r = adw::ComboRow::builder()
        .title("Left sidebar colour")
        .subtitle("Theme: the colour palette's menu colour. Original: the default GNOME look")
        .model(&gtk::StringList::new(&["Original", "Theme"]))
        .selected(d.ws.side_themed() as u32)
        .build();
    let d = d.clone();
    r.connect_selected_notify(move |c| commit(&d, SIDE_THEME, Value::Bool(c.selected() == 1)));
    g.add(&r);
}

fn about(d: &Rc<Dlg>) {
    title(d, "About");
    let backend = d.ws.client.borrow().as_ref().map(|c| c.base_url().to_owned()).unwrap_or_else(|| "not connected".into());
    let ver = d.values.borrow().get("Comfy.InstalledVersion").and_then(Value::as_str).unwrap_or("?").to_owned();
    let pkgs = [("Comfy-GNOME", env!("CARGO_PKG_VERSION").to_owned()), ("ComfyUI backend", format!("{ver} — {backend}")), ("GTK", format!("{}.{}.{}", gtk::major_version(), gtk::minor_version(), gtk::micro_version())), ("Node types", d.nodes.to_string())];
    let g = group(d, "");
    for (k, v) in pkgs {
        let r = adw::ActionRow::builder().title(k).subtitle(v).use_markup(false).subtitle_selectable(true).css_classes(["property"]).build();
        g.add(&r);
    }
}
