// SPDX-License-Identifier: GPL-3.0-only
//! Colour palettes in the ComfyUI frontend's own JSON shape (`id`, `name`, `light_theme`,
//! `colors.{node_slot,litegraph_base,comfy_base}`), so a palette exported from the web UI
//! can be dropped into `~/.config/comfy-gnome/themes/*.json` and shows up in Settings.
//! Built-ins live in `data/palettes/` (extracted from frontend 1.45). Adding a theme source
//! later (colour-site import, ...) only has to produce this JSON.

use serde_json::Value;
use std::cell::RefCell;
use std::collections::HashMap;
use std::path::PathBuf;
use std::rc::Rc;

const BUILTIN: [(&str, &str); 6] = [
    ("dark", include_str!("../data/palettes/dark.json")),
    ("light", include_str!("../data/palettes/light.json")),
    ("solarized", include_str!("../data/palettes/solarized.json")),
    ("arc", include_str!("../data/palettes/arc.json")),
    ("nord", include_str!("../data/palettes/nord.json")),
    ("github", include_str!("../data/palettes/github.json")),
];

#[derive(Default)]
pub struct Palette {
    pub id: String,
    pub name: String,
    pub light: bool,
    slot: HashMap<String, u32>,
    lg: HashMap<String, u32>,
    comfy: HashMap<String, u32>,
}

thread_local! {
    static CURRENT: RefCell<Rc<Palette>> = RefCell::new(Rc::new(parse(BUILTIN[0].1).unwrap_or_default()));
    /// `Comfy.CustomColorPalettes` from the backend: `("custom_<key>", palette json)`, the web's ids.
    static SERVER: RefCell<Vec<(String, String)>> = const { RefCell::new(Vec::new()) };
    static CSS: RefCell<Option<gtk::CssProvider>> = const { RefCell::new(None) };
}

fn color(s: &str) -> Option<u32> {
    if s == "lightgray" {
        return Some(0xd3d3d3);
    }
    crate::canvas::parse_color(s)
}

fn group(v: &Value, k: &str) -> HashMap<String, u32> {
    v["colors"][k].as_object().into_iter().flatten().filter_map(|(k, v)| Some((k.clone(), color(v.as_str()?)?))).collect()
}

/// Relative luminance 0..1 (sRGB weights, no gamma: good enough to tell light from dark).
pub fn luma(c: u32) -> f64 {
    (0.299 * ((c >> 16) & 0xff) as f64 + 0.587 * ((c >> 8) & 0xff) as f64 + 0.114 * (c & 0xff) as f64) / 255.0
}

pub fn parse(json: &str) -> Option<Palette> {
    let v: Value = serde_json::from_str(json).ok()?;
    let mut p = Palette {
        id: v["id"].as_str()?.to_owned(),
        name: v["name"].as_str()?.to_owned(),
        light: v["light_theme"].as_bool().unwrap_or(false),
        slot: group(&v, "node_slot"),
        lg: group(&v, "litegraph_base"),
        comfy: group(&v, "comfy_base"),
    };
    // Hand-made palettes often omit `light_theme` (e.g. "Milk White"): judge by the background instead of
    // assuming dark, or white chrome text lands on a light background.
    if v["light_theme"].is_null() {
        if let Some(&bg) = p.comfy.get("bg-color").or_else(|| p.lg.get("NODE_DEFAULT_BGCOLOR")) {
            p.light = luma(bg) > 0.5;
        }
    }
    Some(p)
}

/// The web frontend's `completePalette`: menu-secondary falls back to menu, then every key the palette
/// leaves out comes from the default light/dark palette.
fn complete(mut p: Palette) -> Palette {
    if let (Some(&m), false) = (p.comfy.get("comfy-menu-bg"), p.comfy.contains_key("comfy-menu-secondary-bg")) {
        p.comfy.insert("comfy-menu-secondary-bg".into(), m);
    }
    if matches!(p.id.as_str(), "dark" | "light") {
        return p;
    }
    if let Some(d) = parse(BUILTIN[p.light as usize].1) {
        for (have, def) in [(&mut p.slot, d.slot), (&mut p.lg, d.lg), (&mut p.comfy, d.comfy)] {
            for (k, c) in def {
                have.entry(k).or_insert(c);
            }
        }
    }
    p
}

thread_local! {
    /// Comfy-GNOME overrides: invert every text colour; Color Hunt palette code (4 × 6 hex) replacing the theme.
    static INVERT: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    static HUNT: RefCell<String> = const { RefCell::new(String::new()) };
}
pub fn set_overrides(invert: bool, hunt: &str) {
    INVERT.with(|c| c.set(invert));
    HUNT.with(|h| *h.borrow_mut() = hunt.to_owned());
}

/// The 4 colours of a Color Hunt code (`"e3fdfdcbf1f5a6e3e971c9ce"`).
pub fn hunt_colors(code: &str) -> Option<[u32; 4]> {
    if code.len() != 24 || !code.is_ascii() {
        return None;
    }
    let mut out = [0; 4];
    for (i, o) in out.iter_mut().enumerate() {
        *o = u32::from_str_radix(&code[i * 6..i * 6 + 6], 16).ok()?;
    }
    Some(out)
}

/// A whole theme from 4 Color Hunt colours: darkest/lightest decide the mode, the most colourful one is the
/// accent, the others tint menus, nodes and widgets. Sockets and anything unlisted come from dark/light.
pub fn from_hunt(code: &str) -> Option<Palette> {
    let mut c = hunt_colors(code)?;
    c.sort_by(|a, b| luma(*a).total_cmp(&luma(*b)));
    let sat = |x: u32| {
        let ch = [(x >> 16) & 0xff, (x >> 8) & 0xff, x & 0xff];
        (*ch.iter().max().unwrap_or(&0) - *ch.iter().min().unwrap_or(&0)) as f64
    };
    let accent = *c.iter().max_by(|a, b| sat(**a).total_cmp(&sat(**b)))?;
    // ponytail: mode = "is the darkest colour dark enough to sit behind text"; a per-palette light/dark choice
    // would go here if users want light themes from dark palettes.
    let light = luma(c[0]) > 0.35;
    let (base, mid, hi) = if light { (c[3], c[2], c[1]) } else { (c[0], c[1], c[2]) };
    let edge = if light { 0xffffff } else { 0x000000 };
    let bg = mix(base, edge, 0.45);
    let ink = |on: u32| if luma(on) > 0.5 { mix(0x141414, c[0], 0.3) } else { mix(0xf4f4f4, c[3], 0.3) };
    let mut p = Palette { id: "hunt".into(), name: "Color Hunt".into(), light, ..Default::default() };
    let d = parse(BUILTIN[light as usize].1)?;
    p.slot = d.slot;
    p.lg = d.lg;
    p.comfy = d.comfy;
    let node = mix(bg, mid, 0.35);
    let title = mix(bg, hi, 0.55);
    let widget = mix(node, edge, 0.3);
    for (k, v) in [
        ("CLEAR_BACKGROUND_COLOR", bg),
        ("NODE_DEFAULT_BGCOLOR", node),
        ("NODE_DEFAULT_COLOR", title),
        ("NODE_TITLE_COLOR", ink(title)),
        ("NODE_SELECTED_TITLE_COLOR", ink(title)),
        ("NODE_TEXT_COLOR", ink(node)),
        ("NODE_DEFAULT_BOXCOLOR", accent),
        ("WIDGET_BGCOLOR", widget),
        ("WIDGET_OUTLINE_COLOR", mix(widget, ink(widget), 0.25)),
        ("WIDGET_TEXT_COLOR", ink(widget)),
        ("WIDGET_SECONDARY_TEXT_COLOR", mix(ink(widget), widget, 0.35)),
        ("WIDGET_DISABLED_TEXT_COLOR", mix(ink(widget), widget, 0.6)),
        ("LINK_COLOR", accent),
    ] {
        p.lg.insert(k.into(), v);
    }
    let menu = mix(base, edge, 0.15);
    for (k, v) in [
        ("bg-color", bg),
        ("fg-color", ink(menu)),
        ("comfy-menu-bg", menu),
        ("comfy-menu-secondary-bg", mix(menu, mid, 0.25)),
        ("comfy-input-bg", mix(bg, edge, 0.3)),
        ("input-text", ink(bg)),
        ("descrip-text", mix(ink(menu), menu, 0.3)),
        ("accent", accent),
    ] {
        p.comfy.insert(k.into(), v);
    }
    Some(p)
}

/// Swap every text colour for its RGB inverse (canvas titles/widgets and GTK foregrounds).
fn invert(p: &mut Palette) {
    for k in ["NODE_TITLE_COLOR", "NODE_SELECTED_TITLE_COLOR", "NODE_TEXT_COLOR", "WIDGET_TEXT_COLOR", "WIDGET_SECONDARY_TEXT_COLOR", "WIDGET_DISABLED_TEXT_COLOR", "BADGE_FG_COLOR"] {
        if let Some(c) = p.lg.get_mut(k) {
            *c ^= 0xffffff;
        }
    }
    for k in ["fg-color", "input-text", "descrip-text", "drag-text", "content-fg", "content-hover-fg"] {
        if let Some(c) = p.comfy.get_mut(k) {
            *c ^= 0xffffff;
        }
    }
}

pub fn inverted() -> bool {
    INVERT.with(std::cell::Cell::get)
}

pub fn user_dir() -> PathBuf {
    gtk::glib::user_config_dir().join("comfy-gnome").join("themes")
}

/// Palettes the user made in the web UI live in the server setting `Comfy.CustomColorPalettes`.
pub fn set_server_palettes(v: Option<&Value>) {
    let list = v.and_then(Value::as_object).into_iter().flatten().map(|(k, p)| (format!("custom_{k}"), p.to_string())).collect();
    SERVER.with(|s| *s.borrow_mut() = list);
}

/// `(id, name)`: built-ins first, then the web UI's custom ones, then user files (id = file stem; a stem that shadows a
/// built-in is ignored).
pub fn list() -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = BUILTIN.iter().filter_map(|(_, j)| parse(j)).map(|p| (p.id, p.name)).collect();
    let mut files: Vec<_> = std::fs::read_dir(user_dir()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "json")).collect();
    files.sort();
    out.extend(SERVER.with(|s| s.borrow().iter().filter_map(|(i, j)| Some((i.clone(), parse(j)?.name))).collect::<Vec<_>>()));
    for f in files {
        let (Some(stem), Some(p)) = (f.file_stem().and_then(|s| s.to_str()), std::fs::read_to_string(&f).ok().and_then(|j| parse(&j))) else { continue };
        if !out.iter().any(|(i, _)| i == stem) {
            out.push((stem.to_owned(), p.name));
        }
    }
    out
}

fn load(id: &str) -> Option<Palette> {
    if let Some((_, j)) = BUILTIN.iter().find(|(i, _)| *i == id) {
        return parse(j);
    }
    if let Some(j) = SERVER.with(|s| s.borrow().iter().find(|(i, _)| i == id).map(|(_, j)| j.clone())) {
        return parse(&j);
    }
    let p = user_dir().join(format!("{id}.json"));
    parse(&std::fs::read_to_string(p).ok()?)
}

/// Make `id` the live palette (unknown id → dark): canvas colours via `lg`/`slot`, GTK chrome via CSS.
/// Callers redraw the canvases.
pub fn set(id: &str) {
    let hunt = HUNT.with(|h| from_hunt(&h.borrow()));
    let mut p = complete(hunt.or_else(|| load(id)).or_else(|| load("dark")).unwrap_or_default());
    let inv = inverted();
    if inv {
        invert(&mut p);
    }
    let p = Rc::new(p);
    adw::StyleManager::default().set_color_scheme(if p.light { adw::ColorScheme::ForceLight } else { adw::ColorScheme::ForceDark });
    // dark/light already look like libadwaita; the rest recolour its named colours.
    let hex = |k: &str| format!("#{:06x}", p.comfy.get(k).copied().unwrap_or(0x202020));
    let mut css = if matches!(p.id.as_str(), "dark" | "light") || p.comfy.is_empty() {
        if inv {
            // libadwaita's own foregrounds, inverted.
            let fg = if p.light { "#ffffff" } else { "#000000" };
            ["window", "view", "headerbar", "sidebar", "card", "popover", "dialog"].iter().map(|n| format!("@define-color {n}_fg_color {fg}; ")).collect()
        } else {
            String::new()
        }
    } else {
        let (bg, menu, sec, input, fg) = (hex("bg-color"), hex("comfy-menu-bg"), hex("comfy-menu-secondary-bg"), hex("comfy-input-bg"), hex("fg-color"));
        format!(
            "@define-color window_bg_color {bg}; @define-color dialog_bg_color {bg}; @define-color window_fg_color {fg};
             @define-color view_bg_color {input}; @define-color view_fg_color {fg};
             @define-color headerbar_bg_color {menu}; @define-color headerbar_fg_color {fg}; @define-color headerbar_backdrop_color {menu};
             @define-color sidebar_bg_color {menu}; @define-color sidebar_fg_color {fg};
             @define-color card_bg_color {sec}; @define-color card_fg_color {fg};
             @define-color popover_bg_color {menu}; @define-color popover_fg_color {fg};"
        )
    };
    if let Some(a) = p.comfy.get("accent") {
        let fg = if luma(*a) > 0.6 { "#000000" } else { "#ffffff" };
        css += &format!(" @define-color accent_bg_color #{a:06x}; @define-color accent_color #{a:06x}; @define-color accent_fg_color {fg};");
    }
    CSS.with(|c| {
        let mut c = c.borrow_mut();
        let prov = c.get_or_insert_with(|| {
            let prov = gtk::CssProvider::new();
            if let Some(d) = gtk::gdk::Display::default() {
                gtk::style_context_add_provider_for_display(&d, &prov, gtk::STYLE_PROVIDER_PRIORITY_USER);
            }
            prov
        });
        prov.load_from_string(&css);
    });
    CURRENT.with(|c| *c.borrow_mut() = p);
    side_css();
}

thread_local!(static CSS_SIDE: std::cell::RefCell<Option<gtk::CssProvider>> = const { std::cell::RefCell::new(None) });

/// Left sidebar in the palette's menu colours: `.cg-side` inside a `.cg-side-themed` root.
/// Its own provider, because `@define-color` is only visible to rules in the same provider.
fn side_css() {
    let p = current();
    let (bg, fg) = (
        format!("#{:06x}", p.comfy("comfy-menu-bg", if p.light { 0xe0e0e0 } else { 0x353535 })),
        format!("#{:06x}", p.comfy("fg-color", if p.light { 0x222222 } else { 0xffffff })),
    );
    let css = format!(
        "@define-color cg_side_bg {bg}; @define-color cg_side_fg {fg};
         .cg-side-themed .cg-side, .cg-side-themed .cg-side headerbar,
         .cg-side-themed .cg-side scrolledwindow, .cg-side-themed .cg-side viewport,
         .cg-side-themed .cg-side list, .cg-side-themed .cg-side list > row
         {{ background-color: @cg_side_bg; color: @cg_side_fg; }}
         .cg-side-themed .cg-side list > row:selected {{ background-color: alpha(@accent_bg_color, 0.35); }}"
    );
    CSS_SIDE.with(|c| {
        let mut c = c.borrow_mut();
        let prov = c.get_or_insert_with(|| {
            let prov = gtk::CssProvider::new();
            if let Some(d) = gtk::gdk::Display::default() {
                gtk::style_context_add_provider_for_display(&d, &prov, gtk::STYLE_PROVIDER_PRIORITY_USER);
            }
            prov
        });
        prov.load_from_string(&css);
    });
}

pub fn current() -> Rc<Palette> {
    CURRENT.with(|c| c.borrow().clone())
}

impl Palette {
    /// A `litegraph_base` colour, `default` when the palette doesn't set it.
    pub fn lg(&self, key: &str, default: u32) -> u32 {
        self.lg.get(key).copied().unwrap_or(default)
    }
    pub fn comfy(&self, key: &str, default: u32) -> u32 {
        self.comfy.get(key).copied().unwrap_or(default)
    }
    /// Socket colour for a type; types the palette doesn't list get the link colour.
    pub fn slot(&self, ty: &str) -> u32 {
        self.slot.get(ty).copied().unwrap_or_else(|| self.lg("LINK_COLOR", 0x99aa99))
    }
}

/// Linear mix of two 0xRRGGBB colours (`t` = share of `b`).
pub fn mix(a: u32, b: u32, t: f64) -> u32 {
    let ch = |s: u32| {
        let (x, y) = (((a >> s) & 0xff) as f64, ((b >> s) & 0xff) as f64);
        ((x + (y - x) * t).round() as u32) << s
    };
    ch(16) | ch(8) | ch(0)
}

#[cfg(test)]
mod tests {
    #[test]
    fn builtins_parse() {
        for (id, j) in super::BUILTIN {
            let p = super::parse(j).unwrap_or_else(|| panic!("{id}"));
            assert_eq!(p.id, id);
            assert!(p.lg("NODE_DEFAULT_BGCOLOR", 0) != 0 && !p.comfy.is_empty(), "{id}");
        }
        assert_eq!(super::mix(0, 0xffffff, 0.5), 0x808080);
    }

    #[test]
    fn milk_white_is_light_and_completed() {
        let j = r##"{"id":"milk_white","name":"Milk White","colors":{"litegraph_base":{"NODE_TITLE_COLOR":"#222"},"comfy_base":{"bg-color":"#DDD","comfy-menu-bg":"#F5F5F5","fg-color":"#222"}}}"##;
        let p = super::complete(super::parse(j).unwrap());
        assert!(p.light);
        assert_eq!(p.comfy("comfy-menu-secondary-bg", 0), 0xf5f5f5);
        assert!(p.lg("WIDGET_DISABLED_TEXT_COLOR", 0) != 0 && p.slot("MODEL") != p.lg("LINK_COLOR", 1));
    }

    #[test]
    fn hunt_palettes_keep_text_readable() {
        assert!(super::hunt_colors("nothex").is_none());
        for code in ["e3fdfdcbf1f5a6e3e971c9ce", "222831393e4600adb5eeeeee", "f9ed69f08a5db83b5e6a2c70"] {
            let p = super::from_hunt(code).unwrap();
            for (bg, fg) in [("NODE_DEFAULT_COLOR", "NODE_TITLE_COLOR"), ("WIDGET_BGCOLOR", "WIDGET_TEXT_COLOR")] {
                let gap = (super::luma(p.lg(bg, 0)) - super::luma(p.lg(fg, 0))).abs();
                assert!(gap > 0.4, "{code} {bg}/{fg} contrast {gap}");
            }
        }
    }
}
